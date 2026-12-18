//! `#[island]`: a component that also runs in the browser.
//!
//! `fn Counter(start: i32) -> View` becomes, like a `#[component]`, `fn Counter(props:
//! CounterProps) -> View` with a props builder, and the props derive `Serialize` and
//! `Deserialize` so the page can carry them to the browser.
//!
//! On the server the function renders the body inside a `<cf-island>` element that names the
//! island and holds its props as JSON. Compiled to wasm it hydrates that element instead, and a
//! `__cf_island_Counter` export lets the islands script start it from the page.
//!
//! `#[island(load = "visible")]` (or `"idle"`, `"interaction"`) adds `data-load` to that
//! element, and the script waits for it before fetching the wasm and starting the island.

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

/// `load = "visible"` and the like, from `#[island(...)]`, as the `Load` variant to name.
fn load(args: TokenStream) -> syn::Result<proc_macro2::Ident> {
    let mut load = None;
    let parser = syn::meta::parser(|meta| {
        if !meta.path.is_ident("load") {
            return Err(meta.error("#[island] takes only `load = \"...\"`"));
        }
        if load.is_some() {
            return Err(meta.error("`load` is given twice"));
        }
        let value: syn::LitStr = meta.value()?.parse()?;
        let variant = match value.value().as_str() {
            "now" => "Now",
            "idle" => "Idle",
            "visible" => "Visible",
            "interaction" => "Interaction",
            _ => {
                return Err(syn::Error::new(
                    value.span(),
                    "`load` is \"now\" (the default), \"idle\", \"visible\" or \"interaction\"",
                ));
            }
        };
        load = Some(proc_macro2::Ident::new(variant, value.span()));
        Ok(())
    });
    syn::parse::Parser::parse2(parser, args)?;
    Ok(load.unwrap_or_else(|| proc_macro2::Ident::new("Now", proc_macro2::Span::call_site())))
}

fn try_expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let load = load(args)?;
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
    if !sig
        .ident
        .to_string()
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(syn::Error::new(
            sig.ident.span(),
            "island names use ASCII letters, digits and `_` only: the islands script finds \
             islands by their export name, which is ASCII",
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
        let __cf_view = ::coldforge::__private::island::render_island(
            #name_text,
            ::coldforge::__private::island::Load::#load,
            props,
            #body,
        );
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
        pub fn #export(
            element: ::coldforge::__private::island::web_sys::Element,
        ) -> ::coldforge::__private::island::wasm_bindgen::JsValue {
            ::coldforge::__private::island::dom::mount(element, #name_text, #name)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &str) -> Result<String, String> {
        let args: TokenStream = args.parse().map_err(|e| format!("{e:?}"))?;
        load(args)
            .map(|ident| ident.to_string())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn load_defaults_to_now_and_names_each_variant() {
        assert_eq!(parsed(""), Ok("Now".into()));
        assert_eq!(parsed(r#"load = "now""#), Ok("Now".into()));
        assert_eq!(parsed(r#"load = "idle""#), Ok("Idle".into()));
        assert_eq!(parsed(r#"load = "visible""#), Ok("Visible".into()));
        assert_eq!(parsed(r#"load = "interaction""#), Ok("Interaction".into()));
    }

    #[test]
    fn load_refuses_what_it_does_not_know() {
        assert!(
            parsed(r#"load = "lazy""#)
                .unwrap_err()
                .contains("\"visible\"")
        );
        assert!(
            parsed(r#"hydrate = "idle""#)
                .unwrap_err()
                .contains("only `load")
        );
        assert!(
            parsed(r#"load = "idle", load = "now""#)
                .unwrap_err()
                .contains("twice")
        );
        assert!(parsed("load = 3").is_err());
    }

    fn expanded(item: &str) -> Result<(), String> {
        try_expand(TokenStream::new(), item.parse().unwrap())
            .map(drop)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn island_names_are_ascii_so_the_boot_registry_can_find_them() {
        assert_eq!(expanded("fn Cafe_2() -> View { todo!() }"), Ok(()));
        let error = expanded("fn Café() -> View { todo!() }").unwrap_err();
        assert!(error.contains("ASCII"), "{error}");
    }
}
