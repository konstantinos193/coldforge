//! Who sent a request: the TCP peer, or, behind a proxy you trust, the visitor it names.
//!
//! `X-Forwarded-For` is a header like any other: anyone can send `X-Forwarded-For: 1.2.3.4`.
//! It is believed only when the connection comes from an address in
//! `COLDFORGE_TRUSTED_PROXIES` (comma-separated IPs or CIDR ranges, such as
//! `127.0.0.1, 10.0.0.0/8`). Then the list is read from the right, skipping trusted proxies, and the
//! first other address is the client: entries to its left were written by the client itself.

use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::{Once, OnceLock};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{Extensions, HeaderMap};

use crate::conn::PeerAddr;

/// The environment variable listing the proxies whose `X-Forwarded-For` is believed.
pub(crate) const TRUSTED_PROXIES_ENV: &str = "COLDFORGE_TRUSTED_PROXIES";

/// The address of the visitor who sent the request, for logs, limits and abuse checks.
///
/// It is the TCP peer, unless that peer is a trusted proxy (see `COLDFORGE_TRUSTED_PROXIES` in
/// the [`serve`](crate::serve) docs), in which case it is the address the proxy reports. `None`
/// when the request did not come through [`serve`](crate::serve), as in unit tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientIp(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self(client_ip(&parts.headers, &parts.extensions)))
    }
}

/// The client address of a request, as [`ClientIp`] describes it.
pub(crate) fn client_ip(headers: &HeaderMap, extensions: &Extensions) -> Option<IpAddr> {
    let peer = extensions.get::<PeerAddr>()?.0.ip();
    let trusted = trusted_proxies().unwrap_or(&[]);
    if looks_like_a_proxy(peer, headers, trusted) {
        static TOLD: Once = Once::new();
        TOLD.call_once(|| {
            tracing::warn!(
                "requests come through a proxy at {peer} that is not in {TRUSTED_PROXIES_ENV}: \
                 every visitor has its address, and they share one rate limit"
            );
        });
    }
    Some(resolve(peer, headers, trusted))
}

/// Whether a request was passed on by a neighbour nobody said to trust: a proxy the app was put
/// behind without `COLDFORGE_TRUSTED_PROXIES`. A visitor can send the header too, but not from a
/// private address.
fn looks_like_a_proxy(peer: IpAddr, headers: &HeaderMap, trusted: &[Range]) -> bool {
    let peer = canonical(peer);
    let near = match peer {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    };
    near && headers.contains_key("x-forwarded-for")
        && !trusted.iter().any(|range| range.contains(peer))
}

fn resolve(peer: IpAddr, headers: &HeaderMap, trusted: &[Range]) -> IpAddr {
    let peer = canonical(peer);
    if !trusted.iter().any(|range| range.contains(peer)) {
        return peer;
    }
    let mut chain = Vec::new();
    for value in headers.get_all("x-forwarded-for") {
        let Ok(value) = value.to_str() else {
            return peer;
        };
        for entry in value.split(',') {
            match entry.trim().parse::<IpAddr>() {
                Ok(ip) => chain.push(canonical(ip)),
                // A malformed list cannot be trusted at all.
                Err(_) => return peer,
            }
        }
    }
    chain
        .iter()
        .rev()
        .find(|ip| !trusted.iter().any(|range| range.contains(**ip)))
        .or_else(|| chain.first())
        .copied()
        .unwrap_or(peer)
}

/// `::ffff:1.2.3.4` is `1.2.3.4`.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

/// An IP range: an address and a prefix length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Range {
    base: IpAddr,
    prefix: u8,
}

impl Range {
    fn parse(text: &str) -> Result<Self, String> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let base = canonical(
            address
                .trim()
                .parse::<IpAddr>()
                .map_err(|_| format!("`{text}` is not an IP address or CIDR range"))?,
        );
        let max = if base.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            None => max,
            Some(prefix) => prefix
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|prefix| *prefix <= max)
                .ok_or_else(|| format!("`{text}` has a prefix length that does not fit"))?,
        };
        Ok(Self { base, prefix })
    }

    fn contains(self, ip: IpAddr) -> bool {
        match (self.base, ip) {
            (IpAddr::V4(base), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(base) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(base), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(base) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// Parse a `COLDFORGE_TRUSTED_PROXIES` value.
fn parse_list(text: &str) -> Result<Vec<Range>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(Range::parse)
        .collect()
}

/// The trusted proxies from the environment, read once. `serve()` checks this at startup, so a
/// typo stops the server instead of trusting the wrong hosts.
pub(crate) fn trusted_proxies() -> Result<&'static [Range], &'static str> {
    static RANGES: OnceLock<Result<Vec<Range>, String>> = OnceLock::new();
    RANGES
        .get_or_init(|| {
            std::env::var(TRUSTED_PROXIES_ENV).map_or_else(
                |_| Ok(Vec::new()),
                |text| parse_list(&text).map_err(|e| format!("{TRUSTED_PROXIES_ENV}: {e}")),
            )
        })
        .as_ref()
        .map(Vec::as_slice)
        .map_err(String::as_str)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;
    use axum::http::HeaderValue;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn forwarded(values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append("x-forwarded-for", HeaderValue::from_str(value).unwrap());
        }
        headers
    }

    #[test]
    fn ranges_parse_and_match() {
        let ranges = parse_list("127.0.0.1, 10.0.0.0/8 ,fd00::/8,::ffff:192.168.1.1").unwrap();
        assert!(ranges[0].contains(ip("127.0.0.1")));
        assert!(!ranges[0].contains(ip("127.0.0.2")));
        assert!(ranges[1].contains(ip("10.200.3.4")));
        assert!(!ranges[1].contains(ip("11.0.0.1")));
        assert!(ranges[2].contains(ip("fd12::1")));
        assert!(!ranges[2].contains(ip("10.0.0.1")));
        assert!(ranges[3].contains(ip("192.168.1.1")));
        assert!(parse_list("0.0.0.0/0").unwrap()[0].contains(ip("8.8.8.8")));
        for bad in ["localhost", "10.0.0.0/33", "::/129", "1.2.3", "10.0.0.0/x"] {
            assert!(parse_list(bad).is_err(), "{bad} was accepted");
        }
        assert!(parse_list("").unwrap().is_empty());
    }

    #[test]
    fn an_untrusted_peer_cannot_claim_another_address() {
        let headers = forwarded(&["1.2.3.4"]);
        assert_eq!(resolve(ip("203.0.113.9"), &headers, &[]), ip("203.0.113.9"));
    }

    #[test]
    fn a_proxy_nobody_named_is_noticed() {
        let passed_on = forwarded(&["198.51.100.7"]);
        let trusted = parse_list("127.0.0.1").unwrap();
        assert!(looks_like_a_proxy(ip("127.0.0.1"), &passed_on, &[]));
        assert!(looks_like_a_proxy(ip("::ffff:172.18.0.2"), &passed_on, &[]));
        assert!(looks_like_a_proxy(ip("fd00::2"), &passed_on, &trusted));
        // Named, not passed on, or a visitor who made the header up.
        assert!(!looks_like_a_proxy(ip("127.0.0.1"), &passed_on, &trusted));
        assert!(!looks_like_a_proxy(ip("127.0.0.1"), &HeaderMap::new(), &[]));
        assert!(!looks_like_a_proxy(ip("203.0.113.9"), &passed_on, &[]));
    }

    #[test]
    fn behind_a_trusted_proxy_the_rightmost_other_address_wins() {
        let trusted = parse_list("127.0.0.1, 10.0.0.0/8").unwrap();
        // The client wrote `6.6.6.6` itself; the proxy appended the real address.
        let headers = forwarded(&["6.6.6.6, 198.51.100.7", "10.0.0.2"]);
        assert_eq!(
            resolve(ip("127.0.0.1"), &headers, &trusted),
            ip("198.51.100.7")
        );
        // No header: the proxy itself.
        assert_eq!(
            resolve(ip("127.0.0.1"), &HeaderMap::new(), &trusted),
            ip("127.0.0.1")
        );
        // Only proxies in the chain: the first one.
        assert_eq!(
            resolve(ip("127.0.0.1"), &forwarded(&["10.1.1.1"]), &trusted),
            ip("10.1.1.1")
        );
        // A malformed header is ignored as a whole.
        assert_eq!(
            resolve(
                ip("127.0.0.1"),
                &forwarded(&["1.1.1.1, nonsense"]),
                &trusted
            ),
            ip("127.0.0.1")
        );
        // IPv4-mapped peers count as IPv4.
        assert_eq!(
            resolve(
                ip("::ffff:127.0.0.1"),
                &forwarded(&["198.51.100.7"]),
                &trusted
            ),
            ip("198.51.100.7")
        );
    }

    #[test]
    fn requests_that_did_not_come_through_serve_have_no_address() {
        assert_eq!(client_ip(&HeaderMap::new(), &Extensions::new()), None);
    }
}
