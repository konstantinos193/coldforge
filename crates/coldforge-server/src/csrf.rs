//! CSRF tokens: a signed double-submit token.
//!
//! The browser holds a token in the `cf_csrf` cookie (`__Host-cf_csrf` over HTTPS), and every `<ActionForm>` repeats it in a
//! hidden `_cf_csrf` field. An action runs only when both are present, equal, and signed with the
//! server's key. Another site can make the browser send the cookie, but cannot read it, so it
//! cannot fill in the field.
//!
//! A token is `<nonce>.<mac>`: 32 random bytes and HMAC-SHA256 of them under the server key, both
//! in hex. The signature means a cookie planted from elsewhere is rejected unless this server made
//! it. It does not say for which browser, so an attacker could still plant a token of their own
//! from a sibling subdomain (cookie tossing). Two rules close that: over HTTPS the cookie is named
//! `__Host-cf_csrf`, which a browser only accepts with `Secure`, `Path=/` and no `Domain`, so a
//! sibling cannot set it, and only the cookie that matches how the request arrived is read; and
//! `Sec-Fetch-Site: same-site` (a sibling subdomain) is refused like `cross-site`.
//!
//! The key comes from `COLDFORGE_SECRET` (at least 32 characters). Without it, a random key is made
//! per process: tokens then stop working on restart and are not shared between instances.

use std::{io, sync::OnceLock};

use axum::http::{HeaderMap, HeaderValue, header};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// The cookie that holds the token, as named over plain HTTP (development).
pub(crate) const COOKIE: &str = "cf_csrf";
/// The same cookie over HTTPS: the `__Host-` prefix stops a sibling subdomain from setting it.
pub(crate) const SECURE_COOKIE: &str = "__Host-cf_csrf";

/// The name of the token cookie for a request: `__Host-cf_csrf` when cookies are `Secure`, else
/// `cf_csrf`. The two never stand in for each other.
pub(crate) const fn cookie_name(secure: bool) -> &'static str {
    if secure { SECURE_COOKIE } else { COOKIE }
}
/// The form field that repeats it.
pub(crate) const FIELD: &str = "_cf_csrf";
/// The header that repeats it, for requests that are not urlencoded forms.
pub(crate) const HEADER: &str = "x-cf-csrf";

const NONCE_LEN: usize = 32;
const MAC_LEN: usize = 32;

type HmacSha256 = Hmac<Sha256>;

static KEY: OnceLock<Option<[u8; 32]>> = OnceLock::new();

fn configured_key(required: bool) -> io::Result<Option<[u8; 32]>> {
    let problem = match std::env::var("COLDFORGE_SECRET") {
        Ok(secret) if secret.len() >= 32 => return Ok(Some(secret_key(&secret))),
        Ok(_) => "COLDFORGE_SECRET must contain at least 32 bytes",
        Err(std::env::VarError::NotPresent) if !required => return Ok(None),
        Err(std::env::VarError::NotPresent) => "COLDFORGE_SECRET is required in production",
        Err(std::env::VarError::NotUnicode(_)) => "COLDFORGE_SECRET must be UTF-8",
    };
    Err(io::Error::new(io::ErrorKind::InvalidInput, problem))
}

/// The key behind tokens and sessions: the SHA-256 of `COLDFORGE_SECRET`.
fn secret_key(secret: &str) -> [u8; 32] {
    Sha256::digest(secret).into()
}

/// Check the configured secret before accepting requests and initialize the process key.
pub(crate) fn initialize_key(required: bool) -> io::Result<()> {
    let configured = configured_key(required)?;
    if configured.is_none() {
        eprintln!(
            "coldforge: COLDFORGE_SECRET is unset. Sessions and form tokens will expire on restart."
        );
    }
    KEY.get_or_init(|| configured.or_else(random))
        .ok_or_else(|| io::Error::other("could not initialize the Coldforge secret"))?;
    Ok(())
}

/// The server key, or `None` if the system could not supply randomness for one. Without a key no
/// token is minted or accepted, so every action is refused: CSRF protection fails closed.
pub(crate) fn key() -> Option<&'static [u8; 32]> {
    KEY.get_or_init(|| match configured_key(false) {
        Ok(configured) => configured.or_else(random),
        Err(error) => {
            tracing::error!(%error, "could not initialize the Coldforge secret");
            None
        }
    })
    .as_ref()
}

pub(crate) fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0; N];
    match getrandom::fill(&mut bytes) {
        Ok(()) => Some(bytes),
        Err(error) => {
            tracing::error!(%error, "no randomness for CSRF tokens: every action will be refused");
            None
        }
    }
}

fn mac(key: &[u8; 32], nonce: &[u8]) -> Option<HmacSha256> {
    // HMAC takes keys of any length, so this is always `Some`.
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).ok()?;
    mac.update(b"coldforge-csrf:");
    mac.update(nonce);
    Some(mac)
}

/// A short name for `text` that says nothing about it, and that only this app's key gives.
/// `purpose` keeps the names of one use apart from another's.
pub(crate) fn label(purpose: &str, text: &str) -> Option<u64> {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key()?).ok()?;
    mac.update(purpose.as_bytes());
    mac.update(text.as_bytes());
    let tag = mac.finalize().into_bytes();
    tag.first_chunk().map(|bytes| u64::from_be_bytes(*bytes))
}

/// A new signed token, or `None` without a key or randomness.
pub(crate) fn mint() -> Option<String> {
    let key = key()?;
    let nonce: [u8; NONCE_LEN] = random()?;
    let tag = mac(key, &nonce)?.finalize().into_bytes();
    Some(format!("{}.{}", hex(&nonce), hex(&tag)))
}

/// Whether `token` was signed by this server.
pub(crate) fn is_signed(token: &str) -> bool {
    let Some(key) = key() else {
        return false;
    };
    let Some((nonce, tag)) = token.split_once('.') else {
        return false;
    };
    let (Some(nonce), Some(tag)) = (unhex::<NONCE_LEN>(nonce), unhex::<MAC_LEN>(tag)) else {
        return false;
    };
    mac(key, &nonce).is_some_and(|mac| mac.verify_slice(&tag).is_ok())
}

/// Every value of the cookie called `name` that the request carries.
pub(crate) fn cookie_values<'a>(
    headers: &'a HeaderMap,
    name: &'a str,
) -> impl Iterator<Item = &'a str> {
    headers
        .get_all(header::COOKIE)
        .into_iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(move |(cookie, _)| *cookie == name)
        .map(|(_, value)| value)
}

/// Every value of the token cookie that fits how the request arrived (`secure`: over HTTPS). Over
/// HTTPS a plain `cf_csrf` cookie is ignored, since a sibling subdomain could have set it.
pub(crate) fn cookies(headers: &HeaderMap, secure: bool) -> impl Iterator<Item = &str> {
    cookie_values(headers, cookie_name(secure))
}

/// The request's signed cookie token, if it has one.
pub(crate) fn cookie_token(headers: &HeaderMap, secure: bool) -> Option<&str> {
    cookies(headers, secure).find(|token| is_signed(token))
}

/// Whether `submitted` (from the form or header) proves the request came from one of our pages.
pub(crate) fn verify(headers: &HeaderMap, secure: bool, submitted: Option<&str>) -> bool {
    let Some(submitted) = submitted else {
        return false;
    };
    // Accept any of the cookies (a browser may send two with different paths), but only when it is
    // the same token as the form's and this server signed it.
    cookies(headers, secure).any(|cookie| {
        bool::from(cookie.as_bytes().ct_eq(submitted.as_bytes())) && is_signed(cookie)
    })
}

/// Whether the browser says the request did not come from this origin: `Sec-Fetch-Site` is
/// `cross-site`, or `same-site`, which is a sibling subdomain and could be one that planted a
/// cookie. `same-origin`, `none` (typed address, bookmark) and a missing header (old browsers,
/// non-browser clients) pass.
pub(crate) fn is_foreign_site(headers: &HeaderMap) -> bool {
    headers.get("sec-fetch-site").is_some_and(|value| {
        let value = value.as_bytes();
        value.eq_ignore_ascii_case(b"cross-site") || value.eq_ignore_ascii_case(b"same-site")
    })
}

/// The `Set-Cookie` value for `token`. `Secure` (and named `__Host-cf_csrf`) when the request came
/// over HTTPS, directly or through a proxy that says so.
pub(crate) fn set_cookie(token: &str, secure: bool) -> Option<HeaderValue> {
    let name = cookie_name(secure);
    let attribute = if secure { "; Secure" } else { "" };
    HeaderValue::try_from(format!(
        "{name}={token}; Path=/; HttpOnly; SameSite=Lax{attribute}"
    ))
    .ok()
}

/// Where islands get the token to call actions with: `GET /_cf/csrf`.
pub(crate) const ENDPOINT: &str = "/_cf/csrf";

/// `GET /_cf/csrf`: the browser's token as plain text, for islands that call actions with
/// `fetch`. The cookie is `HttpOnly`, and putting the token in every page with an island would
/// make those pages uncacheable, so islands ask for it here, once, when they first need it.
///
/// Another site can make the browser request this but cannot read the answer (no CORS headers,
/// `Cross-Origin-Resource-Policy: same-origin`, and `nosniff` with `text/plain`, so a `<script>`
/// tag cannot run it either). A browser that says the request is
/// cross-site or same-site gets `403`.
/// Without a cookie it mints a token and sets it, as a page with a form does.
pub(crate) async fn endpoint(request: axum::extract::Request) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let (parts, _) = request.into_parts();
    if is_foreign_site(&parts.headers) {
        return (StatusCode::FORBIDDEN, [(header::CACHE_CONTROL, "no-store")]).into_response();
    }
    let secure = crate::submit::secure_cookies(&parts.extensions, &parts.uri, &parts.headers);
    let (token, minted) = match cookie_token(&parts.headers, secure) {
        Some(token) => (token.to_owned(), false),
        None => match mint() {
            Some(token) => (token, true),
            None => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    [(header::CACHE_CONTROL, "no-store")],
                )
                    .into_response();
            }
        },
    };
    let mut response = (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (
                axum::http::HeaderName::from_static("cross-origin-resource-policy"),
                "same-origin",
            ),
        ],
        token.clone(),
    )
        .into_response();
    if minted && let Some(cookie) = set_cookie(&token, secure) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0xf)]));
    }
    out
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != N * 2 {
        return None;
    }
    // The length check above leaves no remainder.
    let (pairs, _) = digits.as_chunks::<2>();
    let mut out = [0; N];
    for (byte, &[high, low]) in out.iter_mut().zip(pairs) {
        let digit = |c: u8| {
            char::from(c)
                .to_digit(16)
                .and_then(|d| u8::try_from(d).ok())
        };
        *byte = (digit(high)? << 4) | digit(low)?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_cookie(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::try_from(value).unwrap());
        headers
    }

    #[test]
    fn minted_tokens_verify_and_differ() {
        let a = mint().unwrap();
        let b = mint().unwrap();
        assert_ne!(a, b);
        assert!(is_signed(&a));
        assert_eq!(a.len(), NONCE_LEN * 2 + 1 + MAC_LEN * 2);
    }

    #[test]
    fn forged_or_mangled_tokens_do_not_verify() {
        let token = mint().unwrap();
        let (nonce, tag) = token.split_once('.').unwrap();
        let other = mint().unwrap();
        let (_, other_tag) = other.split_once('.').unwrap();
        assert!(!is_signed(&format!("{nonce}.{other_tag}")));
        assert!(!is_signed(&format!("{nonce}.{}", &tag[..tag.len() - 2])));
        assert!(!is_signed(&format!("{nonce}{tag}")));
        assert!(!is_signed(&format!("{}.{tag}", "0".repeat(NONCE_LEN * 2))));
        assert!(!is_signed(""));
        assert!(!is_signed(&token.to_uppercase().replace('.', "x")));
    }

    #[test]
    fn verify_needs_the_same_signed_token_in_cookie_and_form() {
        let token = mint().unwrap();
        let headers = with_cookie(&format!("theme=dark; {COOKIE}={token}"));
        assert!(verify(&headers, false, Some(&token)));
        assert_eq!(cookie_token(&headers, false), Some(token.as_str()));

        assert!(!verify(&headers, false, None));
        assert!(!verify(&headers, false, Some(&mint().unwrap())));
        assert!(!verify(&HeaderMap::new(), false, Some(&token)));

        // Same value in both places, but not signed by us: a planted cookie.
        let planted = format!("{}.{}", "ab".repeat(NONCE_LEN), "cd".repeat(MAC_LEN));
        let headers = with_cookie(&format!("{COOKIE}={planted}"));
        assert!(!verify(&headers, false, Some(&planted)));
        assert_eq!(cookie_token(&headers, false), None);
    }

    #[test]
    fn any_matching_cookie_counts() {
        let token = mint().unwrap();
        let headers = with_cookie(&format!("{COOKIE}=stale; {COOKIE}={token}"));
        assert!(verify(&headers, false, Some(&token)));
    }

    #[test]
    fn foreign_sites_are_read_from_fetch_metadata() {
        let mut headers = HeaderMap::new();
        assert!(!is_foreign_site(&headers), "a missing header passes");
        for (value, foreign) in [
            ("same-origin", false),
            ("none", false),
            ("cross-site", true),
            ("Cross-Site", true),
            ("same-site", true),
            ("SAME-SITE", true),
        ] {
            headers.insert("sec-fetch-site", HeaderValue::from_static(value));
            assert_eq!(is_foreign_site(&headers), foreign, "{value}");
        }
    }

    #[test]
    fn the_cookie_name_follows_how_the_request_arrived() {
        assert_eq!(cookie_name(false), "cf_csrf");
        assert_eq!(cookie_name(true), "__Host-cf_csrf");
    }

    #[test]
    fn over_https_a_plain_named_cookie_is_ignored() {
        let token = mint().unwrap();
        let plain = with_cookie(&format!("{COOKIE}={token}"));
        assert_eq!(cookie_token(&plain, true), None);
        assert!(!verify(&plain, true, Some(&token)));
        // The same cookie is what plain HTTP reads.
        assert!(verify(&plain, false, Some(&token)));

        let prefixed = with_cookie(&format!("{SECURE_COOKIE}={token}"));
        assert_eq!(cookie_token(&prefixed, true), Some(token.as_str()));
        assert!(verify(&prefixed, true, Some(&token)));
        // Over plain HTTP the prefixed one is not read either.
        assert!(!verify(&prefixed, false, Some(&token)));

        // A tossed plain cookie next to a real prefixed one changes nothing.
        let tossed = mint().unwrap();
        let both = with_cookie(&format!("{COOKIE}={tossed}; {SECURE_COOKIE}={token}"));
        assert_eq!(cookie_token(&both, true), Some(token.as_str()));
        assert!(!verify(&both, true, Some(&tossed)));
    }

    #[test]
    fn cookie_attributes() {
        let plain = set_cookie("t", false).unwrap();
        assert_eq!(plain, "cf_csrf=t; Path=/; HttpOnly; SameSite=Lax");
        let secure = set_cookie("t", true).unwrap();
        assert_eq!(
            secure,
            "__Host-cf_csrf=t; Path=/; HttpOnly; SameSite=Lax; Secure"
        );
    }

    /// Tokens minted before an upgrade of the hash crates must still verify, so the key and the tag
    /// are pinned to what sha2 0.10 and hmac 0.12 produced (and Python's `hmac` agrees).
    #[test]
    fn key_and_tag_match_the_values_before_the_crypto_upgrade() {
        let key = secret_key("0123456789abcdef0123456789abcdef");
        assert_eq!(
            hex(&key),
            "3eb1bd439947eb762998e566ccc2e099c791118b2f40579cc4f7da2b5061b7f9"
        );
        let tag = mac(&key, &[9; NONCE_LEN]).unwrap().finalize().into_bytes();
        assert_eq!(
            hex(&tag),
            "311b4144df5742ee56c0ddb2a893528e6d45551c1c34517ca630ed94c845b4bb"
        );
    }

    #[test]
    fn hex_round_trips() {
        let bytes = [0x00, 0x7f, 0xff, 0x10];
        assert_eq!(hex(&bytes), "007fff10");
        assert_eq!(unhex::<4>("007fff10"), Some(bytes));
        assert_eq!(unhex::<4>("007fff1"), None);
        assert_eq!(unhex::<4>("007fff1g"), None);
        assert_eq!(unhex::<1>("+1"), None);
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};

    async fn get(headers: &[(&str, &str)]) -> (StatusCode, HeaderMap, String) {
        let mut request = Request::get(ENDPOINT);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = endpoint(request.body(Body::empty()).unwrap()).await;
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        (status, headers, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn without_a_cookie_it_mints_one_and_returns_it() {
        let (status, headers, token) = get(&[]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(is_signed(&token));
        let cookie = headers[header::SET_COOKIE].to_str().unwrap();
        assert!(
            cookie.starts_with(&format!("{COOKIE}={token};")),
            "{cookie}"
        );
        assert!(cookie.contains("HttpOnly"));
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
        assert!(
            headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/plain")
        );
    }

    #[tokio::test]
    async fn with_a_cookie_it_returns_that_token_and_sets_nothing() {
        let existing = mint().unwrap();
        let (status, headers, token) = get(&[("cookie", &format!("{COOKIE}={existing}"))]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(token, existing);
        assert!(headers.get(header::SET_COOKIE).is_none());
    }

    #[tokio::test]
    async fn a_forged_cookie_is_replaced() {
        let (_, headers, token) = get(&[("cookie", "cf_csrf=forged.token")]).await;
        assert_ne!(token, "forged.token");
        assert!(headers.get(header::SET_COOKIE).is_some());
    }

    #[tokio::test]
    async fn over_https_the_token_is_a_host_prefixed_cookie_and_a_plain_one_is_replaced() {
        let https = ("x-forwarded-proto", "https");
        let (_, headers, token) = get(&[https]).await;
        let cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
        assert!(
            cookie.starts_with(&format!("{SECURE_COOKIE}={token};")),
            "{cookie}"
        );
        assert!(cookie.contains("; Path=/") && cookie.ends_with("; Secure"));
        assert!(!cookie.contains("Domain"));

        // The prefixed cookie is read back.
        let (_, headers, again) =
            get(&[https, ("cookie", &format!("{SECURE_COOKIE}={token}"))]).await;
        assert_eq!(again, token);
        assert!(headers.get(header::SET_COOKIE).is_none());

        // A validly signed token under the plain name (planted by a sibling) is not accepted.
        let planted = mint().unwrap();
        let (_, headers, fresh) = get(&[https, ("cookie", &format!("{COOKIE}={planted}"))]).await;
        assert_ne!(fresh, planted);
        assert!(headers.get(header::SET_COOKIE).is_some());
    }

    #[tokio::test]
    async fn a_same_site_request_is_refused() {
        let (status, headers, _) = get(&[("sec-fetch-site", "same-site")]).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(headers.get(header::SET_COOKIE).is_none());
        let (status, ..) = get(&[("sec-fetch-site", "same-origin")]).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_cross_site_request_is_refused() {
        let existing = mint().unwrap();
        let (status, headers, body) = get(&[
            ("cookie", &format!("{COOKIE}={existing}")),
            ("sec-fetch-site", "cross-site"),
        ])
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.is_empty());
        assert!(headers.get(header::SET_COOKIE).is_none());
    }
}
