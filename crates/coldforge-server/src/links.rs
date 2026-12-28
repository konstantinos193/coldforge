//! Faster links: the browser fetches a page of this site when a visitor is about to follow a
//! link to it, so the click shows it at once.
//!
//! Every HTML response names a rules file in its `Speculation-Rules` header, which leaves the
//! `Content-Security-Policy` as it is. The rules ask for a *prefetch* only: the HTML is fetched,
//! and nothing on it runs until the page is opened. Browsers without the feature ignore the
//! header.
//!
//! A prefetched page may never be looked at, so the server treats the request with care:
//!
//! - A session with a flash message (or a failed post) waiting refuses it. Rendered now, the
//!   message would be used up unseen. The browser then loads the page normally on the click.
//! - It does not make the session last longer.
//! - `route.rs` handlers refuse it: they are not pages, and may do something when called.
//! - Every action's answer sends `Clear-Site-Data: "prefetchCache"`, so no page from before a
//!   booking or a sign-out shows after it.
//!
//! `[links]` in `coldforge.toml` sets how early (`prefetch`), what to leave out (`exclude`) and
//! page transitions (`transitions`). In a page, `data-no-prefetch` on a link, or on an element
//! around it, leaves it out.

use std::io;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use axum::Extension;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Where the rules are served.
pub(crate) const RULES: &str = "/_cf/speculation.json";
/// The stylesheet that turns page transitions on, linked when `transitions = true`.
pub(crate) const TRANSITIONS: &str = "/_cf/transitions.css";
/// A cross-fade between pages, for visitors who have not asked for less motion.
const TRANSITIONS_CSS: &str =
    "@media (prefers-reduced-motion:no-preference){@view-transition{navigation:auto}}\n";

/// How early a link is prefetched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Prefetch {
    /// Never.
    Off,
    /// When the pointer or a finger goes down on it.
    Conservative,
    /// When the pointer rests on it for a moment.
    #[default]
    Moderate,
    /// On the slightest sign it may be followed.
    Eager,
}

impl Prefetch {
    /// The `eagerness` the browser is given.
    const fn eagerness(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Conservative => Some("conservative"),
            Self::Moderate => Some("moderate"),
            Self::Eager => Some("eager"),
        }
    }
}

impl FromStr for Prefetch {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "conservative" => Ok(Self::Conservative),
            "moderate" => Ok(Self::Moderate),
            "eager" => Ok(Self::Eager),
            _ => Err("expected off, conservative, moderate or eager"),
        }
    }
}

/// The settings `serve()` loaded. A router used without it (in tests) has the defaults.
#[derive(Clone, Debug)]
pub(crate) struct Links {
    rules: Option<Rules>,
    transitions: bool,
}

#[derive(Clone, Debug)]
struct Rules {
    json: Arc<str>,
    /// The header's value: the rules' URL in quotes, with a hash of them, so that browsers may
    /// keep the file for a day and still see a change at once.
    header: HeaderValue,
}

impl Links {
    /// # Errors
    ///
    /// Returns an error if a pattern in `exclude` is not a path on this site.
    pub(crate) fn new(
        prefetch: Prefetch,
        exclude: &[String],
        transitions: bool,
    ) -> io::Result<Self> {
        for pattern in exclude {
            if !pattern.starts_with('/') || pattern.starts_with("//") {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "links.exclude: `{pattern}` must be a path starting with one `/`, \
                         like \"/reports/*\""
                    ),
                ));
            }
        }
        let rules = match prefetch.eagerness() {
            None => None,
            Some(eagerness) => {
                let json = rules(eagerness, exclude);
                let hash = Sha256::digest(json.as_bytes());
                let version: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
                let header = HeaderValue::try_from(format!("\"{RULES}?v={version}\""))
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                Some(Rules {
                    json: json.into(),
                    header,
                })
            }
        };
        Ok(Self { rules, transitions })
    }

    /// Whether pages link the transitions stylesheet.
    pub(crate) const fn transitions(&self) -> bool {
        self.transitions
    }

    /// The settings on a request, or the defaults.
    pub(crate) fn of(extensions: &axum::http::Extensions) -> Self {
        static DEFAULT: OnceLock<Links> = OnceLock::new();
        extensions.get::<Self>().cloned().unwrap_or_else(|| {
            DEFAULT
                .get_or_init(|| {
                    Self::new(Prefetch::default(), &[], false).unwrap_or(Self {
                        rules: None,
                        transitions: false,
                    })
                })
                .clone()
        })
    }

    /// Name the rules file on an HTML response.
    pub(crate) fn announce(&self, headers: &mut HeaderMap) {
        if let Some(rules) = &self.rules {
            headers
                .entry(HeaderName::from_static("speculation-rules"))
                .or_insert_with(|| rules.header.clone());
        }
    }

    /// Have the browser drop every page it fetched ahead: something changed.
    pub(crate) fn forget_prefetched(&self, headers: &mut HeaderMap) {
        if self.rules.is_some() {
            // Appended: an app may clear more on sign-out.
            headers.append(
                HeaderName::from_static("clear-site-data"),
                HeaderValue::from_static("\"prefetchCache\""),
            );
        }
    }
}

/// The rules: any link to this site, but not to files, Coldforge's own URLs, downloads, or what
/// the app leaves out.
fn rules(eagerness: &str, exclude: &[String]) -> String {
    let mut conditions = vec![
        serde_json::json!({ "href_matches": "/*" }),
        serde_json::json!({ "not": { "href_matches": "/_cf/*" } }),
        serde_json::json!({ "not": { "href_matches": "/*.*" } }),
        serde_json::json!({ "not": {
            "selector_matches": "[data-no-prefetch], [data-no-prefetch] *, [download]"
        } }),
    ];
    conditions.extend(
        exclude
            .iter()
            .map(|pattern| serde_json::json!({ "not": { "href_matches": pattern } })),
    );
    serde_json::json!({
        "prefetch": [{ "where": { "and": conditions }, "eagerness": eagerness }]
    })
    .to_string()
}

/// `GET /_cf/speculation.json`.
pub(crate) async fn rules_endpoint(links: Option<Extension<Links>>) -> Response {
    let mut extensions = axum::http::Extensions::new();
    if let Some(Extension(links)) = links {
        extensions.insert(links);
    }
    match Links::of(&extensions).rules {
        Some(rules) => (
            [
                (header::CONTENT_TYPE, "application/speculationrules+json"),
                (header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            rules.json.to_string(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `GET /_cf/transitions.css`.
pub(crate) async fn transitions_endpoint() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        TRANSITIONS_CSS,
    )
        .into_response()
}

/// Whether the browser asks for a page ahead of a click (or renders one ahead, from its address
/// bar), so nobody may ever see the answer.
///
/// `<link rel="prefetch">` sends the same `Sec-Purpose`, but not for a document: an app that
/// fetches a handler that way asked for it, and gets it.
pub(crate) fn is_speculative(headers: &HeaderMap) -> bool {
    let has = |name: &str, wanted: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split([',', ';'])
                    .any(|part| part.trim().eq_ignore_ascii_case(wanted))
            })
    };
    has("sec-purpose", "prefetch") && has("sec-fetch-dest", "document")
}

/// The answer to a prefetch that must not run: the browser forgets it, and loads the page
/// normally when the link is followed.
pub(crate) fn refuse() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::CACHE_CONTROL, "no-store")],
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_only_prefetch_and_leave_out_what_they_should() {
        let links = Links::new(Prefetch::Eager, &["/reports/*".to_owned()], false).unwrap();
        let json: serde_json::Value = serde_json::from_str(&links.rules.unwrap().json).unwrap();
        assert!(json.get("prerender").is_none());
        let rule = &json["prefetch"][0];
        assert_eq!(rule["eagerness"], "eager");
        let conditions = rule["where"]["and"].to_string();
        for left_out in ["/_cf/*", "/*.*", "[data-no-prefetch]", "/reports/*"] {
            assert!(conditions.contains(left_out), "{left_out}: {conditions}");
        }
    }

    #[test]
    fn the_header_changes_with_the_rules() {
        let header = |prefetch| {
            let mut headers = HeaderMap::new();
            Links::new(prefetch, &[], false)
                .unwrap()
                .announce(&mut headers);
            headers.remove("speculation-rules")
        };
        let moderate = header(Prefetch::Moderate).unwrap();
        assert!(
            moderate
                .to_str()
                .unwrap()
                .starts_with("\"/_cf/speculation.json?v=")
        );
        assert_ne!(header(Prefetch::Eager).unwrap(), moderate);
        assert!(header(Prefetch::Off).is_none());
    }

    #[test]
    fn a_pattern_that_is_not_a_path_is_an_error() {
        for pattern in ["reports", "https://example.com/*", "//example.com/", ""] {
            let error = Links::new(Prefetch::Moderate, &[pattern.to_owned()], false).unwrap_err();
            assert!(error.to_string().contains("links.exclude"), "{error}");
        }
    }

    #[test]
    fn only_a_document_fetched_ahead_is_speculative() {
        let is = |purpose: &'static str, dest: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert("sec-purpose", HeaderValue::from_static(purpose));
            headers.insert("sec-fetch-dest", HeaderValue::from_static(dest));
            is_speculative(&headers)
        };
        assert!(is("prefetch", "document"));
        assert!(is("prefetch;prerender", "document"));
        assert!(!is("prefetch", "empty"));
        assert!(!is("other", "document"));
        assert!(!is_speculative(&HeaderMap::new()));
    }
}
