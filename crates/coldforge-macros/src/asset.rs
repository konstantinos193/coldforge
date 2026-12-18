//! `asset!("/images/card.png")`: the content-hashed URL of a file in `public/`.

use proc_macro2::{Span, TokenStream};
use quote::quote;
use sha2::{Digest, Sha256};
use syn::LitStr;

pub(crate) fn expand(input: TokenStream) -> TokenStream {
    match url(input) {
        Ok(url) => quote! { #url },
        Err(error) => error.to_compile_error(),
    }
}

fn url(input: TokenStream) -> syn::Result<String> {
    let literal: LitStr = syn::parse2(input).map_err(|error| {
        syn::Error::new(
            error.span(),
            "asset! takes a string literal: the file's URL, like \"/images/card.png\"",
        )
    })?;
    let path = literal.value();
    let span = literal.span();
    check(&path).map_err(|message| syn::Error::new(span, message))?;
    let root = std::env::var_os("CARGO_MANIFEST_DIR")
        .ok_or_else(|| syn::Error::new(Span::call_site(), "CARGO_MANIFEST_DIR is not set"))?;
    let file = std::path::Path::new(&root)
        .join("public")
        .join(path.trim_start_matches('/'));
    let bytes = std::fs::read(&file).map_err(|_| {
        syn::Error::new(
            span,
            format!("no file public{path}: asset! names a file in public/"),
        )
    })?;
    Ok(hashed_url(&path, &hex(&Sha256::digest(&bytes))))
}

/// The same rules `public/` is served by: an absolute URL, no `..`, no hidden files outside
/// `/.well-known/`.
fn check(path: &str) -> Result<(), String> {
    if !path.starts_with('/') {
        return Err(format!("asset! URLs start with `/`: \"/{path}\""));
    }
    if path.contains('\\') || path.contains('?') || path.contains('#') {
        return Err("asset! takes a plain path, without `\\`, `?` or `#`".to_owned());
    }
    let mut parts = path[1..].split('/').enumerate();
    if parts.any(|(index, part)| {
        part.is_empty()
            || part == ".."
            || (part.starts_with('.') && !(index == 0 && part == ".well-known"))
    }) {
        return Err(format!(
            "{path} is not served from public/ (empty, `..` or hidden parts)"
        ));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// Kept in step with `coldforge-router`'s `hashed_url`, which names the URL the file is served
/// at; `examples/hello`'s tests fetch one.
fn hashed_url(url: &str, digest: &str) -> String {
    let hash = &digest[..16];
    let (folder, name) = url.rsplit_once('/').unwrap_or(("", url));
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => {
            format!("{folder}/{stem}.{hash}.{extension}")
        }
        _ => format!("{folder}/{name}.{hash}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_public_serves_are_accepted() {
        assert!(check("/images/card.png").is_ok());
        assert!(check("/.well-known/security.txt").is_ok());
        for bad in [
            "images/card.png",
            "/images/../secret",
            "/.env",
            "/images/.hidden",
            "//x",
            "/a\\b",
            "/a?b",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_hash_goes_before_the_extension() {
        let digest = "0123456789abcdef0123";
        assert_eq!(
            hashed_url("/images/card.png", digest),
            "/images/card.0123456789abcdef.png"
        );
        assert_eq!(hashed_url("/LICENSE", digest), "/LICENSE.0123456789abcdef");
    }
}
