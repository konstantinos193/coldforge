//! Redirects to pages the compiler knows exist.

use std::fmt;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

/// A page of this app: the `Route` enum generated from `app/`, whose `Display` is the URL.
///
/// [`Redirect::to`] only takes these, so a redirect to a page that does not exist does not
/// compile, and a redirect cannot leave the site by accident.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a page of this app",
    label = "expected a `Route`, like `Route::Home`",
    note = "for a URL that is not a page in `app/` (another site, a `route.rs` handler, a query \
            string), use `Redirect::to_url`"
)]
pub trait AppRoute: fmt::Display {}

impl<T: AppRoute + ?Sized> AppRoute for &T {}

/// Send the browser to another URL.
///
/// Return it from an action (or a handler) to go to a page once the work is done:
///
/// ```ignore
/// Ok(Redirect::to(Route::Booking { id }))
/// ```
///
/// [`to`](Redirect::to) answers `303 See Other`, so the browser follows with a `GET` and a
/// reload does not post the form again.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a redirect does nothing until it is returned as the response"]
pub struct Redirect {
    status: StatusCode,
    location: String,
    back: bool,
}

impl Redirect {
    /// Go to a page of this app with `303 See Other`.
    ///
    /// A route whose first segment is empty renders as `//segment`, which a browser reads as a
    /// host on another site. Leading slashes, backslashes and tabs or line breaks (browsers
    /// ignore those in a URL) are collapsed to one `/`, so the redirect stays on this site.
    pub fn to(route: impl AppRoute) -> Self {
        Self {
            status: StatusCode::SEE_OTHER,
            location: on_site(route.to_string()),
            back: false,
        }
    }

    /// From an action: go back to the page the form was on with `303 See Other`, so it renders
    /// again with fresh data. Goes to `/` when the post did not come from an `<ActionForm>`.
    pub fn back() -> Self {
        Self {
            status: StatusCode::SEE_OTHER,
            location: "/".to_owned(),
            back: true,
        }
    }

    /// The page has moved for good: `308 Permanent Redirect`. Browsers and search engines
    /// remember it, and the method and body are kept.
    pub fn permanent(route: impl AppRoute) -> Self {
        Self {
            status: StatusCode::PERMANENT_REDIRECT,
            location: on_site(route.to_string()),
            back: false,
        }
    }

    /// Go to any URL with `303 See Other`. Nothing checks it: prefer [`Redirect::to`] for pages,
    /// and never pass a URL taken from the request, which would make an open redirect.
    ///
    /// A URL that cannot be a header value (a line break, say) answers `500` instead.
    pub fn to_url(url: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SEE_OTHER,
            location: url.into(),
            back: false,
        }
    }

    /// The status it answers with.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Where it sends the browser. For [`Redirect::back`] that is `/` until the action runner
    /// fills in the form's page.
    #[must_use]
    pub fn location(&self) -> &str {
        &self.location
    }
}

/// Keep a rendered route on this site: a location that starts with `/` followed by another `/`
/// or `\` (or a tab or line break a browser would skip) would be read as `//host`. Collapse that
/// run to a single `/` rather than refuse, so a route with an empty segment still goes to a page
/// of this app instead of answering an error. Anything else is returned as it is.
fn on_site(location: String) -> String {
    const SKIPPED: [char; 5] = ['/', '\\', '\t', '\r', '\n'];
    match location.strip_prefix('/') {
        Some(rest) if rest.starts_with(SKIPPED) => {
            format!("/{}", rest.trim_start_matches(SKIPPED))
        }
        _ => location,
    }
}

impl IntoResponse for Redirect {
    fn into_response(self) -> Response {
        match HeaderValue::try_from(self.location) {
            Ok(location) => {
                let mut response = (self.status, [(header::LOCATION, location)]).into_response();
                if self.back {
                    response.extensions_mut().insert(crate::submit::Back);
                }
                response
            }
            Err(_) => crate::Error::internal("redirect to a URL that is not a valid header value")
                .into_response(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Page(&'static str);

    impl fmt::Display for Page {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
    }

    impl AppRoute for Page {}

    fn location(response: &Response) -> Option<&str> {
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
    }

    #[test]
    fn to_is_see_other() {
        let redirect = Redirect::to(Page("/rooms/1"));
        assert_eq!(redirect.status(), StatusCode::SEE_OTHER);
        assert_eq!(redirect.location(), "/rooms/1");
        let response = redirect.into_response();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), Some("/rooms/1"));
    }

    #[test]
    fn a_route_cannot_redirect_to_another_host() {
        for (rendered, expected) in [
            ("//evil.example", "/evil.example"),
            ("///evil.example/x", "/evil.example/x"),
            ("/\\evil.example", "/evil.example"),
            ("/\t/evil.example", "/evil.example"),
            ("//", "/"),
            ("/a//b", "/a//b"),
            ("/rooms/1", "/rooms/1"),
        ] {
            assert_eq!(
                Redirect::to(Page(rendered)).location(),
                expected,
                "{rendered:?}"
            );
            assert_eq!(Redirect::permanent(Page(rendered)).location(), expected);
        }
    }

    #[test]
    fn permanent_is_308_and_takes_references() {
        let page = Page("/about");
        let response = Redirect::permanent(&page).into_response();
        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(location(&response), Some("/about"));
    }

    #[test]
    fn back_is_marked_for_the_action_runner() {
        let response = Redirect::back().into_response();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(location(&response), Some("/"));
        assert!(response.extensions().get::<crate::submit::Back>().is_some());
        let to = Redirect::to(Page("/x")).into_response();
        assert!(to.extensions().get::<crate::submit::Back>().is_none());
    }

    #[test]
    fn to_url_goes_anywhere_but_never_splits_headers() {
        let response = Redirect::to_url("https://example.com/?a=1").into_response();
        assert_eq!(location(&response), Some("https://example.com/?a=1"));

        let response = Redirect::to_url("/x\r\nSet-Cookie: a=b").into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
        assert_eq!(location(&response), None);
    }
}
