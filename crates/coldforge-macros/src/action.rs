//! `#[action]`.
//!
//! `#[action] async fn book(...)` becomes a unit struct `book` that stands for the endpoint:
//!
//! - `book::call(...)` is the function as written, to call it directly (in tests, say).
//! - `<book as Action>::PATH` is its URL, `/_cf/action/<hash>`. The hash comes from the name
//!   alone, so moving an action to another file keeps its URL.
//! - `book` renders as that URL in an attribute: `<form method="post" action={book}>`.
//! - `book::__cf_handle` runs the extractors and the function for one request. The router that
//!   `coldforge-router` generates mounts it as `POST PATH`.
//!
//! Arguments are extractors, as in an Axum handler: any number that work on request parts
//! (`State`, `Path`, headers), then optionally one that reads the body (`Form<T>`) last.

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{FnArg, ItemFn};

/// The URL prefix every action is mounted under.
const PREFIX: &str = "/_cf/action/";

pub fn expand(args: TokenStream, item: TokenStream) -> TokenStream {
    match try_expand(args, item) {
        Ok(tokens) => tokens,
        Err(error) => error.to_compile_error(),
    }
}

fn try_expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !args.is_empty() {
        return Err(syn::Error::new(
            args.span(),
            "#[action] takes no arguments yet",
        ));
    }
    let function: ItemFn = syn::parse2(item)?;
    let ItemFn {
        attrs, sig, block, ..
    } = function;
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err(syn::Error::new(
            sig.generics.span(),
            "#[action] functions cannot be generic",
        ));
    }

    let mut types = Vec::new();
    for input in &sig.inputs {
        match input {
            FnArg::Receiver(receiver) => {
                return Err(syn::Error::new(
                    receiver.span(),
                    "#[action] functions cannot take `self`",
                ));
            }
            FnArg::Typed(typed) => types.push(&*typed.ty),
        }
    }

    let name = sig.ident.clone();
    let plain_name = name.unraw().to_string();
    let path = format!("{PREFIX}{:016x}", hash(&plain_name));

    // Docs describe the action, so they go on the struct. Everything else (`#[allow]`, `#[cfg]`
    // on the body...) stays on the function.
    let (docs, fn_attrs): (Vec<_>, Vec<_>) = attrs
        .into_iter()
        .partition(|attr| attr.path().is_ident("doc"));
    let fallback_doc = docs.is_empty().then(|| {
        let text = format!("The `{plain_name}` action, mounted at `POST {path}`.");
        quote! { #[doc = #text] }
    });

    let mut call_sig = sig.clone();
    call_sig.ident = format_ident!("call", span = name.span());

    let handle = handler(&sig, &types);

    Ok(quote! {
        #(#docs)*
        #fallback_doc
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct #name;

        impl #name {
            /// Run the action directly, outside a request, with the values its extractors would
            /// produce.
            #(#fn_attrs)*
            pub #call_sig #block

            #handle
        }

        impl ::coldforge::__private::Action for #name {
            const NAME: &'static str = #plain_name;
            const PATH: &'static str = #path;
        }

        impl ::coldforge::__private::view::AttributeValue for #name {
            fn render_attribute(
                &self,
                name: &str,
                out: &mut ::coldforge::__private::view::HtmlWriter,
            ) {
                out.attribute(name, <Self as ::coldforge::__private::Action>::PATH);
            }
        }
    })
}

/// `__cf_handle`: extract every argument from the request, call the action, respond.
///
/// It is generic over the app state, with one bound per argument spanned on the argument's type,
/// so a wrong extractor fails to compile with the error on that type. The last argument may read
/// the body: it is bound on `FromRequest<S, M>`, and `M` is inferred, so a parts-only extractor
/// works there too.
fn handler(sig: &syn::Signature, types: &[&syn::Type]) -> TokenStream {
    let axum = quote! { ::coldforge::__private::axum };
    let output_span = match &sig.output {
        syn::ReturnType::Default => sig.ident.span(),
        syn::ReturnType::Type(_, ty) => ty.span(),
    };
    let args: Vec<_> = (0..types.len())
        .map(|i| format_ident!("__cf_arg{i}"))
        .collect();
    let call = if sig.asyncness.is_some() {
        quote_spanned! {output_span=> Self::call(#(#args),*).await }
    } else {
        quote_spanned! {output_span=> Self::call(#(#args),*) }
    };
    let respond = quote_spanned! {output_span=>
        ::coldforge::__private::axum::response::IntoResponse::into_response(#call)
    };

    let arguments: Vec<_> = types.iter().zip(&args).collect();
    let Some(((last_type, last_arg), parts)) = arguments.split_last() else {
        return quote! {
            #[doc(hidden)]
            pub async fn __cf_handle<__CfState>(
                _: #axum::extract::Request,
                _: &__CfState,
            ) -> #axum::response::Response
            where
                __CfState: ::core::marker::Send + ::core::marker::Sync,
            {
                #respond
            }
        };
    };
    let part_bounds = parts.iter().map(|(ty, _)| {
        let span = ty.span();
        quote_spanned! {span=> #ty: #axum::extract::FromRequestParts<__CfState> }
    });
    let last_bound = {
        let span = last_type.span();
        quote_spanned! {span=> #last_type: #axum::extract::FromRequest<__CfState, __CfVia> }
    };
    let reject = quote! {
        ::core::result::Result::Err(rejection) => {
            return #axum::response::IntoResponse::into_response(rejection);
        }
    };
    let extract_parts = parts.iter().map(|(ty, arg)| {
        let span = ty.span();
        quote_spanned! {span=>
            let #arg = match <#ty as #axum::extract::FromRequestParts<__CfState>>
                ::from_request_parts(&mut __cf_parts, __cf_state).await
            {
                ::core::result::Result::Ok(value) => value,
                #reject
            };
        }
    });
    let split = (!parts.is_empty()).then(|| {
        quote! {
            let (mut __cf_parts, __cf_body) = __cf_request.into_parts();
            #(#extract_parts)*
            let __cf_request = #axum::extract::Request::from_parts(__cf_parts, __cf_body);
        }
    });
    let extract_last = {
        let span = last_type.span();
        quote_spanned! {span=>
            let #last_arg = match <#last_type as #axum::extract::FromRequest<__CfState, __CfVia>>
                ::from_request(__cf_request, __cf_state).await
            {
                ::core::result::Result::Ok(value) => value,
                #reject
            };
        }
    };

    quote! {
        #[doc(hidden)]
        pub async fn __cf_handle<__CfState, __CfVia>(
            __cf_request: #axum::extract::Request,
            __cf_state: &__CfState,
        ) -> #axum::response::Response
        where
            __CfState: ::core::marker::Send + ::core::marker::Sync,
            #(#part_bounds,)*
            #last_bound,
        {
            #split
            #extract_last
            #respond
        }
    }
}

/// FNV-1a, 64 bits. Stable across builds, platforms and Rust versions, unlike `DefaultHasher`.
fn hash(name: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in b"coldforge-action:".iter().chain(name.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::hash;

    #[test]
    fn hash_is_fnv1a_and_never_changes() {
        // Changing the hash moves every action's URL, which breaks forms already rendered in
        // browsers during a deploy. These values are pinned on purpose.
        assert_eq!(hash("sign"), 0xd925_16ef_6ff9_2286);
        assert_ne!(hash("sign"), hash("sign_"));
    }
}
