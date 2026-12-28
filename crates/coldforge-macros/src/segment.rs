//! `#[page]` and `#[layout]`.
//!
//! The user's function stays as written. Next to it we generate `__cf_segment`, which the
//! generated router calls with a copy of the request parts: it runs every argument's
//! `FromRequestParts` extractor, calls the function and turns its output into a view or an
//! error response. The router runs the segments of one route concurrently.
//!
//! `__cf_segment` is generic over the app state and bounds each extractor on it, so a wrong
//! extractor fails to compile with the error on the argument's type.

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{FnArg, ItemFn, Type};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Page,
    Layout,
    /// `guard.rs`: generates `__cf_guard` instead, which answers `()` rather than a view.
    Guard,
}

impl Kind {
    fn attribute(self) -> &'static str {
        match self {
            Kind::Page => "#[page]",
            Kind::Layout => "#[layout]",
            Kind::Guard => "#[guard]",
        }
    }
}

pub fn expand(kind: Kind, args: TokenStream, item: TokenStream) -> TokenStream {
    match try_expand(kind, args, item) {
        Ok(tokens) => tokens,
        Err(error) => error.to_compile_error(),
    }
}

/// `cache(revalidate = "60s", tags = ["rooms"])` or `static(tags = ["rooms"], params = f)`,
/// from `#[page(...)]`: seconds (none for a static page), tags, and for a static page with
/// parameters the function listing its URLs.
#[derive(Debug, Default, PartialEq, Eq)]
struct Cache {
    revalidate: Option<u64>,
    tags: Vec<String>,
    /// The path of the function, as written.
    params: Option<String>,
}

const PAGE_ARGUMENTS: &str =
    "#[page] takes `cache(revalidate = \"60s\", tags = [\"...\"])` or `static`";

fn cache(args: TokenStream) -> syn::Result<Option<Cache>> {
    let mut cache = None;
    let parser = syn::meta::parser(|meta| {
        let is_static = meta.path.is_ident("static");
        if !is_static && !meta.path.is_ident("cache") {
            return Err(meta.error(PAGE_ARGUMENTS));
        }
        if cache.is_some() {
            return Err(meta.error("give `cache(...)` or `static` once, not both"));
        }
        if !is_static && !meta.input.peek(syn::token::Paren) {
            return Err(meta.error("`cache` needs settings: cache(revalidate = \"60s\")"));
        }
        let mut revalidate = None;
        let mut tags = Vec::new();
        let mut params = None;
        if meta.input.peek(syn::token::Paren) {
            meta.parse_nested_meta(|inner| {
                if !is_static && inner.path.is_ident("revalidate") {
                    let value: syn::Lit = inner.value()?.parse()?;
                    revalidate = Some(seconds(&value)?);
                    Ok(())
                } else if inner.path.is_ident("tags") {
                    let list: syn::ExprArray = inner.value()?.parse()?;
                    for element in list.elems {
                        match element {
                            syn::Expr::Lit(syn::ExprLit {
                                lit: syn::Lit::Str(tag),
                                ..
                            }) if !tag.value().is_empty() => tags.push(tag.value()),
                            other => {
                                return Err(syn::Error::new(
                                    other.span(),
                                    "a tag is a non-empty string: tags = [\"rooms\"]",
                                ));
                            }
                        }
                    }
                    Ok(())
                } else if is_static && inner.path.is_ident("params") {
                    let path: syn::Path = inner.value()?.parse()?;
                    params = Some(quote::ToTokens::to_token_stream(&path).to_string());
                    Ok(())
                } else if is_static {
                    Err(inner.error(
                        "`static(...)` takes `tags` and `params`: a static page is kept until a tag drops it",
                    ))
                } else {
                    Err(inner.error("`cache(...)` takes `revalidate` and `tags`"))
                }
            })?;
        }
        if !is_static && revalidate.is_none() {
            return Err(meta.error(
                "`cache(...)` needs `revalidate = \"60s\"`; for a page kept until a tag drops it, use `static`",
            ));
        }
        cache = Some(Cache {
            revalidate,
            tags,
            params,
        });
        Ok(())
    });
    syn::parse::Parser::parse2(parser, args)?;
    Ok(cache)
}

/// `"90s"`, `"5m"`, `"2h"`, `"1d"` or a number of seconds, as seconds (at least one).
fn seconds(value: &syn::Lit) -> syn::Result<u64> {
    let error = || {
        syn::Error::new(
            value.span(),
            "`revalidate` is a duration like \"30s\", \"5m\", \"2h\" or \"1d\", at least one second",
        )
    };
    let seconds = match value {
        syn::Lit::Int(int) => int.base10_parse::<u64>().map_err(|_| error())?,
        syn::Lit::Str(text) => {
            let text = text.value();
            let text = text.trim();
            let (number, unit) = text.split_at(
                text.find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(text.len()),
            );
            let number: u64 = number.parse().map_err(|_| error())?;
            let unit = match unit.trim() {
                "" | "s" => 1,
                "m" => 60,
                "h" => 3_600,
                "d" => 86_400,
                _ => return Err(error()),
            };
            number.checked_mul(unit).ok_or_else(error)?
        }
        _ => return Err(error()),
    };
    if seconds == 0 {
        return Err(error());
    }
    Ok(seconds)
}

fn try_expand(kind: Kind, args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let cache = match kind {
        Kind::Page => cache(args)?,
        Kind::Layout | Kind::Guard => {
            if !args.is_empty() {
                return Err(syn::Error::new(
                    args.span(),
                    if kind == Kind::Layout {
                        "#[layout] takes no arguments: put `cache(...)` on the page"
                    } else {
                        "#[guard] takes no arguments: it covers the folder its file is in"
                    },
                ));
            }
            None
        }
    };
    let function: ItemFn = syn::parse2(item)?;
    let signature = &function.sig;
    if !signature.generics.params.is_empty() || signature.generics.where_clause.is_some() {
        return Err(syn::Error::new(
            signature.generics.span(),
            format!("{} functions cannot be generic", kind.attribute()),
        ));
    }

    let mut types = Vec::new();
    for input in &signature.inputs {
        match input {
            FnArg::Receiver(receiver) => {
                return Err(syn::Error::new(
                    receiver.span(),
                    format!("{} functions cannot take `self`", kind.attribute()),
                ));
            }
            FnArg::Typed(typed) => types.push(&*typed.ty),
        }
    }

    if let Some(ty) = types
        .iter()
        .find(|ty| crate::action::body_extractor(ty).is_some())
    {
        let name = crate::action::body_extractor(ty).unwrap_or_default();
        return Err(syn::Error::new(
            ty.span(),
            format!(
                "`{name}` reads the request body, and a {} {}: take it in an \
                 #[action], which forms post to",
                kind.attribute(),
                if kind == Kind::Guard {
                    "runs before it is read"
                } else {
                    "answers GET"
                }
            ),
        ));
    }

    if kind == Kind::Layout && !types.iter().any(|ty| is_children(ty)) {
        return Err(syn::Error::new(
            signature.ident.span(),
            "a layout must take `children: Children` and render `{children}` where the page goes",
        ));
    }

    let name = &signature.ident;
    let args: Vec<_> = (0..types.len())
        .map(|i| format_ident!("__cf_arg{i}"))
        .collect();
    let extract = types.iter().zip(&args).map(|(ty, arg)| {
        let span = ty.span();
        quote_spanned! {span=>
            let #arg = match <#ty as ::coldforge::__private::axum::extract::FromRequestParts<__CfState>>
                ::from_request_parts(__cf_parts, __cf_state).await
            {
                ::core::result::Result::Ok(value) => value,
                ::core::result::Result::Err(rejection) => {
                    return ::core::result::Result::Err(
                        ::coldforge::__private::axum::response::IntoResponse::into_response(rejection),
                    );
                }
            };
        }
    });
    let bounds = types.iter().map(|ty| {
        let span = ty.span();
        quote_spanned! {span=>
            #ty: ::coldforge::__private::axum::extract::FromRequestParts<__CfState>
        }
    });
    let output_span = match &signature.output {
        syn::ReturnType::Default => signature.ident.span(),
        syn::ReturnType::Type(_, ty) => ty.span(),
    };
    let mut call_name = name.clone();
    call_name.set_span(output_span);
    let call = if signature.asyncness.is_some() {
        quote_spanned! {output_span=> #call_name(#(#args),*).await }
    } else {
        quote_spanned! {output_span=> #call_name(#(#args),*) }
    };
    let (into, output, segment_name) = if kind == Kind::Guard {
        (
            quote_spanned! {output_span=> ::coldforge::__private::IntoGuard::into_guard },
            quote! { () },
            format_ident!("__cf_guard"),
        )
    } else {
        (
            quote_spanned! {output_span=> ::coldforge::__private::IntoSegment::into_segment },
            quote! { ::coldforge::__private::view::View },
            format_ident!("__cf_segment"),
        )
    };
    let finish = quote_spanned! {output_span=> #into(#call) };
    let segment_doc = format!(
        "Generated by `{}`: extracts, calls `{name}`, renders.",
        kind.attribute()
    );

    let cache_const = (kind == Kind::Page).then(|| {
        let settings = match &cache {
            Some(Cache {
                revalidate, tags, ..
            }) => {
                let revalidate = match revalidate {
                    Some(seconds) => quote! {
                        ::core::option::Option::Some(::core::time::Duration::from_secs(#seconds))
                    },
                    None => quote! { ::core::option::Option::None },
                };
                quote! {
                    ::core::option::Option::Some(::coldforge::__private::PageCache {
                        revalidate: #revalidate,
                        tags: &[#(#tags),*],
                    })
                }
            }
            None => quote! { ::core::option::Option::None },
        };
        let params = match cache.as_ref().and_then(|cache| cache.params.as_deref()) {
            Some(path) => {
                // Parsed from tokens a moment ago: it parses again.
                let path: TokenStream = path.parse().unwrap_or_default();
                // `coldforge::app!()` names the state's type where it includes the pages, one
                // module up from this one.
                quote! {
                    ::core::option::Option::Some(|__cf_state| {
                        ::coldforge::__private::static_params::<super::__CfAppState, _, _>(
                            #path,
                            __cf_state,
                        )
                    })
                }
            }
            None => quote! { ::core::option::Option::None },
        };
        quote! {
            /// Generated by `#[page]`: the page's cache settings.
            #[doc(hidden)]
            pub const __CF_CACHE: ::core::option::Option<::coldforge::__private::PageCache> =
                #settings;

            /// Generated by `#[page]`: the URLs of a static page with parameters, rendered when
            /// the server starts.
            #[doc(hidden)]
            pub const __CF_PARAMS: ::core::option::Option<::coldforge::__private::ParamsFn> =
                #params;
        }
    });

    Ok(quote! {
        #function

        #cache_const

        #[doc = #segment_doc]
        #[doc(hidden)]
        pub async fn #segment_name<__CfState>(
            __cf_parts: &mut ::coldforge::__private::axum::http::request::Parts,
            __cf_state: &__CfState,
        ) -> ::core::result::Result<
            #output,
            ::coldforge::__private::axum::response::Response,
        >
        where
            __CfState: ::core::marker::Send + ::core::marker::Sync,
            #(#bounds,)*
        {
            #(#extract)*
            #finish
        }
    })
}

/// Whether `ty` is `Children` (by its last path segment, so `coldforge::Children` works too).
fn is_children(ty: &Type) -> bool {
    match ty {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "Children"),
        Type::Paren(inner) => is_children(&inner.elem),
        Type::Group(inner) => is_children(&inner.elem),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &str) -> Result<Option<Cache>, String> {
        cache(args.parse().unwrap()).map_err(|e| e.to_string())
    }

    #[test]
    fn cache_settings_parse_durations_and_tags() {
        assert_eq!(parsed(""), Ok(None));
        let cache = |revalidate: u64, tags: &[&str]| {
            Ok(Some(Cache {
                revalidate: Some(revalidate),
                tags: tags.iter().map(|t| (*t).to_owned()).collect(),
                params: None,
            }))
        };
        assert_eq!(parsed(r#"cache(revalidate = "60s")"#), cache(60, &[]));
        assert_eq!(
            parsed(r#"cache(revalidate = "5m", tags = ["rooms", "home"])"#),
            cache(300, &["rooms", "home"])
        );
        assert_eq!(parsed(r#"cache(revalidate = "2h")"#), cache(7_200, &[]));
        assert_eq!(parsed(r#"cache(revalidate = "1d")"#), cache(86_400, &[]));
        assert_eq!(parsed("cache(revalidate = 90)"), cache(90, &[]));
    }

    #[test]
    fn static_pages_take_only_tags() {
        let kept = |tags: &[&str]| {
            Ok(Some(Cache {
                revalidate: None,
                tags: tags.iter().map(|t| (*t).to_owned()).collect(),
                params: None,
            }))
        };
        assert_eq!(parsed("static"), kept(&[]));
        assert_eq!(parsed(r#"static(tags = ["docs"])"#), kept(&["docs"]));
        assert_eq!(
            parsed(r#"static(tags = ["rooms"], params = crate::rooms::all)"#),
            Ok(Some(Cache {
                revalidate: None,
                tags: vec!["rooms".to_owned()],
                params: Some("crate :: rooms :: all".to_owned()),
            }))
        );
    }

    #[test]
    fn bad_cache_settings_say_what_is_expected() {
        for (args, message) in [
            (r#"cache(revalidate = "0s")"#, "at least one second"),
            (r#"cache(revalidate = "10 parsecs")"#, "a duration like"),
            (r#"cache(tags = ["a"])"#, "needs `revalidate"),
            (
                r#"cache(revalidate = "1m", tags = [""])"#,
                "non-empty string",
            ),
            (
                r#"cache(revalidate = "1m", tags = [rooms])"#,
                "non-empty string",
            ),
            (
                r#"cache(revalidate = "1m", ttl = 3)"#,
                "takes `revalidate` and `tags`",
            ),
            (r#"cache(tags = ["a"])"#, "use `static`"),
            (r#"static(revalidate = "1m")"#, "takes `tags` and `params`"),
            (
                r#"cache(revalidate = "1m", params = f)"#,
                "takes `revalidate` and `tags`",
            ),
            (r#"static(params = "f")"#, "expected identifier"),
            (r#"static, cache(revalidate = "1m")"#, "not both"),
            (r#"stale"#, "or `static`"),
            ("cache", "needs settings"),
        ] {
            let error = parsed(args).unwrap_err();
            assert!(error.contains(message), "{args}: {error}");
        }
    }
}
