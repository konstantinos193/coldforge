use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Expr, Generics, Ident, Type, Visibility};

pub(crate) struct Prop {
    pub name: Ident,
    pub ty: Type,
    pub default: Option<Expr>,
}

pub(crate) fn default_value(attrs: &[syn::Attribute]) -> syn::Result<Option<Expr>> {
    let mut default = None;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("prop")) {
        attr.parse_nested_meta(|meta| {
            if default.is_some() {
                return Err(meta.error("a prop can have only one default"));
            }
            if meta.path.is_ident("optional") {
                default = Some(syn::parse_quote!(::core::default::Default::default()));
            } else if meta.path.is_ident("default") {
                default = Some(meta.value()?.parse()?);
            } else {
                return Err(meta.error("expected `optional` or `default = expression`"));
            }
            Ok(())
        })?;
    }
    Ok(default)
}

pub(crate) fn builder(
    props: &Ident,
    generics: &Generics,
    vis: &Visibility,
    fields: &[Prop],
) -> TokenStream {
    let builder = format_ident!("{props}Builder");
    let required: Vec<_> = fields.iter().filter(|p| p.default.is_none()).collect();
    let states: Vec<_> = (0..required.len())
        .map(|i| format_ident!("__CfP{i}"))
        .collect();
    let mut builder_generics = generics.clone();
    for state in &states {
        builder_generics
            .params
            .push(syn::parse_quote!(#state = ::coldforge::__private::view::MissingProp));
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let (builder_impl, builder_ty, builder_where) = builder_generics.split_for_impl();
    let original_args: Vec<_> = generics
        .params
        .iter()
        .map(|param| match param {
            syn::GenericParam::Type(ty) => {
                let name = &ty.ident;
                quote!(#name)
            }
            syn::GenericParam::Lifetime(lt) => {
                let lt = &lt.lifetime;
                quote!(#lt)
            }
            syn::GenericParam::Const(value) => {
                let name = &value.ident;
                quote!(#name)
            }
        })
        .collect();
    let initial = states
        .iter()
        .map(|_| quote!(::coldforge::__private::view::MissingProp));
    let final_types: Vec<_> = required.iter().map(|p| &p.ty).collect();
    let mut state_index = 0;
    let builder_fields = fields
        .iter()
        .map(|prop| {
            let name = &prop.name;
            let ty = if prop.default.is_some() {
                let ty = &prop.ty;
                quote!(#ty)
            } else {
                let state = &states[state_index];
                state_index += 1;
                quote!(#state)
            };
            quote! { #name: #ty }
        })
        .collect::<Vec<_>>();
    let defaults = fields.iter().map(|prop| {
        let name = &prop.name;
        match &prop.default {
            Some(value) => quote!(#name: #value),
            None => quote!(#name: ::coldforge::__private::view::MissingProp),
        }
    });
    let names: Vec<_> = fields.iter().map(|p| &p.name).collect();
    let setters = fields.iter().map(|prop| {
        let name = &prop.name;
        let ty = &prop.ty;
        let result_states: Vec<_> = required
            .iter()
            .zip(&states)
            .map(|(field, state)| {
                if field.name == *name {
                    quote!(#ty)
                } else {
                    quote!(#state)
                }
            })
            .collect();
        let values = fields.iter().map(|field| {
            let field = &field.name;
            if field == name {
                quote!(#field: value)
            } else {
                quote!(#field: self.#field)
            }
        });
        quote! {
            #[doc = "Set this component prop."]
            pub fn #name(self, value: #ty) -> #builder<#(#original_args,)* #(#result_states,)*> {
                #builder { #(#values,)* __cf_marker: ::core::marker::PhantomData }
            }
        }
    });
    quote! {
        #[doc = "Type-checked component props builder. Required props must be set before build."]
        #[must_use]
        #vis struct #builder #builder_generics #builder_where {
            #(#builder_fields,)*
            __cf_marker: ::core::marker::PhantomData<fn() -> #props #ty_generics>,
        }

        impl #impl_generics #props #ty_generics #where_clause {
            #[doc(hidden)]
            pub fn __cf_builder() -> #builder<#(#original_args,)* #(#initial,)*> {
                #builder { #(#defaults,)* __cf_marker: ::core::marker::PhantomData }
            }

            #[doc(hidden)]
            pub fn __cf_builder_from(self) -> #builder<#(#original_args,)* #(#final_types,)*> {
                #builder { #(#names: self.#names,)* __cf_marker: ::core::marker::PhantomData }
            }
        }

        impl #builder_impl #builder #builder_ty #builder_where {
            #(#setters)*
        }

        impl #impl_generics #builder<#(#original_args,)* #(#final_types,)*> #where_clause {
            #[doc = "Build props after every required value has been supplied."]
            pub fn __cf_build(self) -> #props #ty_generics {
                #props { #(#names: self.#names,)* }
            }
        }
    }
}
