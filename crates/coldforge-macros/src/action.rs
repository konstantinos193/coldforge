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
//! The router implements `Mounted` for every action it finds in `app/`, and `#[action]` asserts it,
//! so an action anywhere else is a compile error naming the function.
//!
//! Arguments are extractors, as in an Axum handler: any number that work on request parts
//! (`State`, `Path`, headers), then optionally one that reads the body (`Form<T>`) last.
//!
//! `#[action(client = path::TO_STUB)]` names the `ServerAction<T>` an island calls it with, and
//! checks at compile time that the stub names this action and sends the `T` of its `Form<T>`.
//! `#[action(upload = "50MB")]` sets the largest upload this action takes.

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

/// What `#[action(...)]` says.
#[derive(Default)]
struct Options {
    /// `client = path`: the stub an island calls it with.
    client: Option<syn::Path>,
    /// `upload = "50MB"`, in bytes.
    upload: Option<usize>,
}

/// Read "50MB": a whole number of KB, MB or GB, of 1024 each as `max_upload_bytes` counts.
fn size(text: &syn::LitStr) -> syn::Result<usize> {
    let value = text.value();
    let upper = value.trim().to_ascii_uppercase();
    [("KB", 1_usize << 10), ("MB", 1 << 20), ("GB", 1 << 30)]
        .iter()
        .find_map(|(unit, bytes)| {
            let number = upper.strip_suffix(unit)?.trim().parse::<usize>().ok()?;
            number.checked_mul(*bytes).filter(|bytes| *bytes > 0)
        })
        .ok_or_else(|| syn::Error::new(text.span(), "expected a size like \"50MB\" (KB, MB or GB)"))
}

fn options(args: TokenStream) -> syn::Result<Options> {
    let Options {
        mut client,
        mut upload,
    } = Options::default();
    let parser = syn::meta::parser(|meta| {
        if meta.path.is_ident("upload") {
            if upload.is_some() {
                return Err(meta.error("`upload` is given twice"));
            }
            upload = Some(size(&meta.value()?.parse()?)?);
            return Ok(());
        }
        if !meta.path.is_ident("client") {
            return Err(
                meta.error("#[action] takes only `client = path::TO_STUB` and `upload = \"50MB\"`")
            );
        }
        if client.is_some() {
            return Err(meta.error("`client` is given twice"));
        }
        client = Some(meta.value()?.parse::<syn::Path>()?);
        Ok(())
    });
    syn::parse::Parser::parse2(parser, args)?;
    Ok(Options { client, upload })
}

fn try_expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let Options { client, upload } = options(args)?;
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
    // Axum reads the body once, so a body extractor that is not last would fail in the generated
    // routes file, far from the cause. Say it here, on the argument.
    if let Some((_, misplaced)) = types.split_last()
        && let Some(ty) = misplaced.iter().find(|ty| body_extractor(ty).is_some())
    {
        let name = body_extractor(ty).unwrap_or_default();
        return Err(syn::Error::new(
            ty.span(),
            format!(
                "`{name}` reads the request body, so it must be the action's last argument: \
                 move it after the others"
            ),
        ));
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
    let upload = upload.map(|bytes| {
        quote! {
            const UPLOAD_LIMIT: ::core::option::Option<usize> = ::core::option::Option::Some(#bytes);
        }
    });
    let rules = types.last().map(|last| {
        quote_spanned! {last.span()=>
            fn rules() -> &'static [::coldforge::__private::view::FieldRules] {
                #[allow(unused_imports)]
                use ::coldforge::__private::{WithRules as _, WithoutRules as _};
                (&::coldforge::__private::Probe::<#last>::new()).__cf_rules()
            }
        }
    });
    let client_check = match &client {
        Some(client) => client_check(client, &plain_name, types.last().copied())?,
        None => TokenStream::new(),
    };

    // Only the router generated from `app/` implements `Mounted`, so an action anywhere else
    // fails here, on the function's name, instead of answering 404.
    let mounted_check = quote_spanned! {name.span()=>
        const _: () = ::coldforge::__private::assert_mounted::<#name>();
    };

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
            #upload
            #rules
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

        #mounted_check
        #client_check
    })
}

/// The compile-time checks for `client = stub`: the stub names this action, and sends what its
/// last argument (`Form<T>`) reads.
fn client_check(
    client: &syn::Path,
    name: &str,
    last: Option<&syn::Type>,
) -> syn::Result<TokenStream> {
    let Some(last) = last else {
        return Err(syn::Error::new(
            client.span(),
            "`client` needs the action to read a `Form<T>`, as its last argument",
        ));
    };
    let wrong_name = format!(
        "the stub given as `client` does not name this action: use `ServerAction::new(\"{name}\")`"
    );
    let span = client.span();
    let input = quote_spanned! {last.span()=>
        <#last as ::coldforge::__private::ActionInput>::Input
    };
    // Only methods of the stub are named, not its type, so the check works whatever features
    // the server crate enables.
    Ok(quote_spanned! {span=>
        const _: () = {
            if !::coldforge::__private::same_name(#client.name(), #name) {
                ::core::panic!(#wrong_name);
            }
        };
        const _: fn() = || {
            let _: ::core::marker::PhantomData<#input> = #client.__cf_input();
        };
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
            // A form with rules is checked here; everything else is extracted as it is.
            #[allow(unused_imports)]
            use ::coldforge::__private::{WithRules as _, WithoutRules as _};
            let #last_arg = match (&::coldforge::__private::Probe::<#last_type, __CfVia>::new())
                .__cf_extract(__cf_request, __cf_state).await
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

/// The name of a type that reads the request body (`Form<T>`, `Json<T>`, `Multipart`...), which
/// only the last argument of a handler may be.
pub(crate) fn body_extractor(ty: &syn::Type) -> Option<String> {
    const BODY: &[&str] = &[
        "Form",
        "Json",
        "Multipart",
        "Bytes",
        "String",
        "Request",
        "RawForm",
        "Body",
    ];
    let syn::Type::Path(path) = ty else {
        return None;
    };
    let last = path.path.segments.last()?.ident.to_string();
    BODY.contains(&last.as_str()).then_some(last)
}

#[cfg(test)]
mod tests {
    use super::{TokenStream, hash, options};

    fn parsed(args: &str) -> Result<Option<String>, String> {
        let args: TokenStream = args.parse().map_err(|e| format!("{e:?}"))?;
        options(args)
            .map(|options| {
                options
                    .client
                    .map(|path| quote::ToTokens::to_token_stream(&path).to_string())
            })
            .map_err(|e| e.to_string())
    }

    #[test]
    fn client_is_optional_and_a_path() {
        assert_eq!(parsed(""), Ok(None));
        assert_eq!(
            parsed("client = stubs::BOOK"),
            Ok(Some("stubs :: BOOK".into()))
        );
        assert!(
            parsed("server = BOOK")
                .unwrap_err()
                .contains("only `client")
        );
        assert!(
            parsed("client = A, client = B")
                .unwrap_err()
                .contains("twice")
        );
        assert!(parsed("client = 3").is_err());
    }

    #[test]
    fn upload_is_a_size() {
        let limit = |args: &str| {
            options(args.parse().unwrap())
                .map(|options| options.upload)
                .map_err(|e| e.to_string())
        };
        assert_eq!(limit(""), Ok(None));
        assert_eq!(limit("upload = \"50MB\""), Ok(Some(50 * 1024 * 1024)));
        assert_eq!(limit("upload = \"64KB\""), Ok(Some(64 * 1024)));
        for wrong in [
            "upload = \"lots\"",
            "upload = \"-1MB\"",
            "upload = \"99999999999999999999GB\"",
        ] {
            assert!(limit(wrong).is_err(), "{wrong}");
        }
        assert!(
            limit("upload = \"1MB\", upload = \"2MB\"")
                .unwrap_err()
                .contains("twice")
        );
    }

    #[test]
    fn hash_is_fnv1a_and_never_changes() {
        // Changing the hash moves every action's URL, which breaks forms already rendered in
        // browsers during a deploy. These values are pinned on purpose.
        assert_eq!(hash("sign"), 0xd925_16ef_6ff9_2286);
        assert_ne!(hash("sign"), hash("sign_"));
    }
}
