//! `#[component]`: a function becomes a tag usable in `view!`.
//!
//! `fn Card(title: String, children: View) -> View` becomes `fn Card(props: CardProps) -> View`
//! plus `struct CardProps { pub title: String, pub children: View }`. A `<Card title="x">` tag
//! builds the struct with a literal, so a missing, unknown or misspelled prop is a compile error
//! on the tag.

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
        return Err(syn::Error::new(
            args.span(),
            "#[component] takes no arguments",
        ));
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
            "component names start with a capital letter, so `view!` can tell them from HTML tags",
        ));
    }
    if let Some(asyncness) = sig.asyncness {
        return Err(syn::Error::new(
            asyncness.span(),
            "components cannot be async: load data in the page and pass it as props",
        ));
    }

    let mut names = Vec::new();
    let mut fields = Vec::new();
    let mut props_fields = Vec::new();
    for input in &sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err(syn::Error::new(
                input.span(),
                "components cannot take `self`",
            ));
        };
        let Pat::Ident(pat) = &*typed.pat else {
            return Err(syn::Error::new(
                typed.pat.span(),
                "component props must be plain names, like `title: String`",
            ));
        };
        let ident = &pat.ident;
        if ident.to_string().starts_with("__cf") {
            return Err(syn::Error::new(
                ident.span(),
                "prop names starting with __cf are reserved for Coldforge",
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
        // Parameters cannot carry doc comments, so every prop gets a generated one.
        let doc = format!("The `{ident}` prop.");
        names.push(quote! { #pat });
        fields.push(quote! { #(#field_attrs)* #[doc = #doc] pub #ident: #ty });
    }

    let name = sig.ident.clone();
    let props = format_ident!("{}Props", name);
    let generics = sig.generics.clone();
    let (_, ty_generics, where_clause) = generics.split_for_impl();
    let vis = function.vis.clone();
    let props_doc = format!("Props for the [`{name}`] component.");
    let builder = crate::props::builder(&props, &generics, &vis, &props_fields);

    // Same function, now taking the props struct and unpacking it into the original names.
    let block = function.block.clone();
    *function.block = syn::parse_quote! {{
        let #props { #(#names),* } = props;
        #block
    }};
    function.sig.inputs = syn::parse_quote! { props: #props #ty_generics };
    function
        .attrs
        .push(syn::parse_quote! { #[allow(non_snake_case)] });

    Ok(quote! {
        #function

        #[doc = #props_doc]
        #vis struct #props #generics #where_clause {
            #(#fields,)*
        }

        #builder
    })
}
