//! `#[island]`: a component that also runs in the browser.
//!
//! `fn Counter(start: i32) -> View` becomes, like a `#[component]`, `fn Counter(props:
//! CounterProps) -> View` with a props builder, and the props derive `Serialize` and
//! `Deserialize` so the page can carry them to the browser.
//!
//! On the server the function renders the body inside a `<cf-island>` element that names the
//! island and holds its props as JSON. Compiled to wasm it hydrates that element instead, and a
//! `__cf_island_Counter` export lets the islands script start it from the page.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{FnArg, ItemFn, Pat};

pub fn expand(args: TokenStream, item: TokenStream) -> TokenStream {
    match try_expand(args, item) {
        Ok(tokens) => tokens,
        Err(error) => error.to_compile_error(),
    }
}

fn try_expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !args.is_empty() {
        return Err(syn::Error::new(args.span(), "#[island] takes no arguments"));
    }
    let mut function: ItemFn = syn::parse2(item)?;
    let sig = &function.sig;
    if !sig
        .ident
        .to_string()
        .starts_with(|c: char| c.is_ascii_uppercase())
    {
        return Err(syn::Error::new(
            sig.ident.span(),
            "island names start with a capital letter, so `view!` can tell them from HTML tags",
        ));
    }
    if let Some(asyncness) = sig.asyncness {
        return Err(syn::Error::new(
            asyncness.span(),
            "islands cannot be async: load data in the page and pass it as props",
        ));
    }
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new(
            sig.generics.span(),
            "islands cannot be generic: the browser starts them by name",
        ));
    }

    let mut names = Vec::new();
    let mut fields = Vec::new();
    let mut props_fields = Vec::new();
    for input in &sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err(syn::Error::new(input.span(), "islands cannot take `self`"));
        };
        let Pat::Ident(pat) = &*typed.pat else {
            return Err(syn::Error::new(
                typed.pat.span(),
                "island props must be plain names, like `start: i32`",
            ));
        };
        let ident = &pat.ident;
        if ident.to_string().starts_with("__cf") {
            return Err(syn::Error::new(
                ident.span(),
                "prop names starting with __cf are reserved for Coldforge",
            ));
        }
        if ident == "children" {
            return Err(syn::Error::new(
                ident.span(),
                "islands cannot take children: props travel to the browser as JSON, and markup \
                 rendered on the server cannot. Put the children in the island, or wrap the \
                 island in a component",
            ));
        }
        let ty = &typed.ty;
        let field_attrs = typed
            .attrs
            .iter()
            .filter(|attr| !attr.path().is_ident("prop"));
        props_fields.push(crate::props::Prop {
            name: ident.clone(),
            ty: (**ty).clone(),
            default: crate::props::default_value(&typed.attrs)?,
        });
        let doc = format!("The `{ident}` prop.");
        names.push(ident.clone());
        fields.push(quote! { #(#field_attrs)* #[doc = #doc] pub #ident: #ty });
    }

    let name = sig.ident.clone();
    let name_text = name.to_string();
    let props = format_ident!("{}Props", name);
    let export = format_ident!("__cf_island_{}", name);
    let vis = function.vis.clone();
    let props_doc = format!("Props for the [`{name}`] island.");
    let builder = crate::props::builder(&props, &sig.generics, &vis, &props_fields);

    let block = function.block.clone();
    let body = quote! {
        |props: #props| {
            let #props { #(#names),* } = props;
            #block
        }
    };
    *function.block = syn::parse_quote! {{
        #[cfg(not(target_arch = "wasm32"))]
        let __cf_view = ::coldforge::__private::island::render_island(#name_text, props, #body);
        #[cfg(target_arch = "wasm32")]
        let __cf_view = ::coldforge::__private::island::dom::island(props, #body);
        __cf_view
    }};
    function.sig.inputs = syn::parse_quote! { props: #props };
    function
        .attrs
        .push(syn::parse_quote! { #[allow(non_snake_case)] });

    Ok(quote! {
        #function

        #[doc = #props_doc]
        #[derive(
            ::coldforge::__private::island::serde::Serialize,
            ::coldforge::__private::island::serde::Deserialize,
        )]
        #[serde(crate = "::coldforge::__private::island::serde")]
        #vis struct #props {
            #(#fields,)*
        }

        #builder

        /// Starts the island in the browser; the islands script calls it.
        #[cfg(target_arch = "wasm32")]
        #[doc(hidden)]
        #[::coldforge::__private::island::wasm_bindgen::prelude::wasm_bindgen(
            wasm_bindgen = ::coldforge::__private::island::wasm_bindgen
        )]
        #[allow(non_snake_case)]
        pub fn #export(element: ::coldforge::__private::island::web_sys::Element) {
            ::coldforge::__private::island::dom::mount(element, #name_text, #name);
        }
    })
}
