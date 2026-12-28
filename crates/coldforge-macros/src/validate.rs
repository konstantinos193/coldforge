//! `#[derive(Validate)]`: the rules of a form, from the attributes on its fields.

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Field, Fields, Lit, LitStr};

pub fn expand(item: TokenStream) -> TokenStream {
    match syn::parse2(item).and_then(try_expand) {
        Ok(tokens) => tokens,
        Err(error) => error.to_compile_error(),
    }
}

/// What the attributes on one field say.
#[derive(Default)]
struct Rules {
    /// Each rule as an expression, with its message.
    rules: Vec<TokenStream>,
    required: bool,
    custom: Vec<syn::Path>,
}

fn try_expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.ident.span(),
            "#[derive(Validate)] is for the struct a form is read into",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(
            input.ident.span(),
            "#[derive(Validate)] needs named fields: a form sends names",
        ));
    };
    let case = rename_all(&input.attrs)?;

    let mut entries = Vec::new();
    let mut checks = Vec::new();
    for field in &fields.named {
        let mut rules = Rules::default();
        for attr in &field.attrs {
            if attr.path().is_ident("validate") {
                read(attr, &mut rules)?;
            }
        }
        if rules.rules.is_empty() && rules.custom.is_empty() {
            continue;
        }
        let Some(ident) = &field.ident else { continue };
        let name = form_name(field, case.as_deref())?;
        if !rules.rules.is_empty() {
            let Rules { rules: list, .. } = &rules;
            let required = rules.required || !is_option(&field.ty);
            entries.push(quote! {
                ::coldforge::__private::view::FieldRules {
                    name: #name,
                    required: #required,
                    rules: &[#(#list),*],
                }
            });
        }
        for custom in &rules.custom {
            let span = custom.span();
            checks.push(quote_spanned! {span=>
                if let ::core::result::Result::Err(message) = #custom(&self.#ident) {
                    __cf_report(#name, ::core::convert::Into::into(message));
                }
            });
        }
    }

    let ident = &input.ident;
    let (generics, arguments, bounds) = input.generics.split_for_impl();
    // The browser never checks these (the attributes on the input do), so the rules stay out of
    // an island's WebAssembly.
    Ok(quote! {
        #[cfg(not(target_arch = "wasm32"))]
        #[automatically_derived]
        impl #generics ::coldforge::Validate for #ident #arguments #bounds {
            const RULES: &'static [::coldforge::__private::view::FieldRules] = &[#(#entries),*];

            fn __cf_custom(
                &self,
                __cf_report: &mut dyn ::core::ops::FnMut(
                    &'static str,
                    ::std::borrow::Cow<'static, str>,
                ),
            ) {
                let _ = &__cf_report;
                #(#checks)*
            }
        }
        #[cfg(target_arch = "wasm32")]
        #[automatically_derived]
        impl #generics ::coldforge::Validate for #ident #arguments #bounds {
            const RULES: &'static [::coldforge::__private::view::FieldRules] = &[];
        }
    })
}

/// Read one `#[validate(...)]`.
fn read(attr: &syn::Attribute, out: &mut Rules) -> syn::Result<()> {
    let mut rules: Vec<TokenStream> = Vec::new();
    let mut message: Option<LitStr> = None;
    let customs = out.custom.len();
    let rule = quote! { ::coldforge::__private::view::Rule };
    attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("required") {
            out.required = true;
            rules.push(quote! { #rule::Required });
        } else if meta.path.is_ident("email") {
            rules.push(quote! { #rule::Email });
        } else if meta.path.is_ident("length") {
            let (min, max) = bounds(&meta)?;
            let whole = |bound: &Option<Bound>| -> syn::Result<TokenStream> {
                match bound {
                    None => Ok(quote! { ::core::option::Option::None }),
                    Some(bound) => {
                        let length = bound.text.parse::<usize>().map_err(|_| {
                            syn::Error::new(bound.span, "a length is a whole number of characters")
                        })?;
                        Ok(quote! { ::core::option::Option::Some(#length) })
                    }
                }
            };
            let (low, high) = (whole(&min)?, whole(&max)?);
            in_order(&min, &max)?;
            rules.push(quote! { #rule::Length { min: #low, max: #high } });
        } else if meta.path.is_ident("range") {
            let (min, max) = bounds(&meta)?;
            in_order(&min, &max)?;
            let decimal = |bound: &Option<Bound>| bound.as_ref().is_some_and(|b| b.decimal);
            let whole = !decimal(&min) && !decimal(&max);
            let number = |bound: &Option<Bound>| match bound {
                None => quote! { ::core::option::Option::None },
                Some(bound) => {
                    let value = bound.value;
                    quote! { ::core::option::Option::Some(#value) }
                }
            };
            let (min, max) = (number(&min), number(&max));
            rules.push(quote! { #rule::Range { min: #min, max: #max, whole: #whole } });
        } else if meta.path.is_ident("pattern") {
            let pattern: LitStr = meta.value()?.parse()?;
            if let Err(error) = regex_lite::Regex::new(&pattern.value()) {
                return Err(syn::Error::new(
                    pattern.span(),
                    format!("this pattern does not work: {error}"),
                ));
            }
            rules.push(quote! { #rule::Pattern(#pattern) });
        } else if meta.path.is_ident("custom") {
            out.custom.push(meta.value()?.parse()?);
        } else if meta.path.is_ident("message") {
            if message.is_some() {
                return Err(meta.error("`message` is given twice"));
            }
            message = Some(meta.value()?.parse()?);
        } else {
            return Err(meta.error(
                "expected `required`, `email`, `length(min = .., max = ..)`, \
                 `range(min = .., max = ..)`, `pattern = \"..\"`, `custom = function` or \
                 `message = \"..\"`",
            ));
        }
        Ok(())
    })?;
    if let Some(message) = &message
        && rules.is_empty()
    {
        let text = if out.custom.len() > customs {
            "a `custom` function returns its own message"
        } else {
            "`message` replaces the message of a rule: add one next to it"
        };
        return Err(syn::Error::new(message.span(), text));
    }
    let message = match message {
        Some(message) => quote! { ::core::option::Option::Some(#message) },
        None => quote! { ::core::option::Option::None },
    };
    out.rules
        .extend(rules.into_iter().map(|rule| quote! { (#rule, #message) }));
    Ok(())
}

/// A number after `min =` or `max =`.
struct Bound {
    text: String,
    value: f64,
    decimal: bool,
    span: Span,
}

/// `(min = .., max = ..)`: at least one of them.
fn bounds(meta: &syn::meta::ParseNestedMeta<'_>) -> syn::Result<(Option<Bound>, Option<Bound>)> {
    let (mut min, mut max) = (None, None);
    let written = meta.input.fork().parse::<proc_macro2::Group>();
    if written.is_ok_and(|group| group.stream().is_empty()) {
        return Err(meta.error("give `min`, `max` or both"));
    }
    meta.parse_nested_meta(|meta| {
        let slot = if meta.path.is_ident("min") {
            &mut min
        } else if meta.path.is_ident("max") {
            &mut max
        } else {
            return Err(meta.error("expected `min = ..` or `max = ..`"));
        };
        if slot.is_some() {
            return Err(meta.error("given twice"));
        }
        let value = meta.value()?;
        let negative = value.parse::<Option<syn::Token![-]>>()?.is_some();
        let literal: Lit = value.parse()?;
        let span = literal.span();
        let (digits, decimal) = match &literal {
            Lit::Int(int) => (int.base10_digits().to_owned(), false),
            Lit::Float(float) => (float.base10_digits().to_owned(), true),
            _ => return Err(syn::Error::new(span, "expected a number")),
        };
        let text = if negative {
            format!("-{digits}")
        } else {
            digits
        };
        let value = text
            .parse()
            .map_err(|_| syn::Error::new(span, "expected a number"))?;
        *slot = Some(Bound {
            text,
            value,
            decimal,
            span,
        });
        Ok(())
    })?;
    if min.is_none() && max.is_none() {
        return Err(meta.error("give `min`, `max` or both"));
    }
    Ok((min, max))
}

fn in_order(min: &Option<Bound>, max: &Option<Bound>) -> syn::Result<()> {
    match (min, max) {
        (Some(min), Some(max)) if min.value > max.value => Err(syn::Error::new(
            max.span,
            "`max` is below `min`, so nothing would pass",
        )),
        _ => Ok(()),
    }
}

fn is_option(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(path)
        if path.path.segments.last().is_some_and(|last| last.ident == "Option"))
}

/// Call `found` with the value of `key` in the `#[serde(...)]` attributes: `key = ".."` or
/// `key(deserialize = "..")`. Everything else there is serde's business.
fn serde_value(attrs: &[syn::Attribute], key: &str) -> syn::Result<Option<LitStr>> {
    let mut found = None;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            let ours = meta.path.is_ident(key);
            if meta.input.peek(syn::Token![=]) {
                let value: syn::Expr = meta.value()?.parse()?;
                if ours
                    && let syn::Expr::Lit(literal) = value
                    && let Lit::Str(text) = literal.lit
                {
                    found = Some(text);
                }
            } else if meta.input.peek(syn::token::Paren) {
                meta.parse_nested_meta(|inner| {
                    if inner.input.peek(syn::Token![=]) {
                        let value: syn::Expr = inner.value()?.parse()?;
                        if ours
                            && inner.path.is_ident("deserialize")
                            && let syn::Expr::Lit(literal) = value
                            && let Lit::Str(text) = literal.lit
                        {
                            found = Some(text);
                        }
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })?;
    }
    Ok(found)
}

fn rename_all(attrs: &[syn::Attribute]) -> syn::Result<Option<String>> {
    Ok(serde_value(attrs, "rename_all")?.map(|case| case.value()))
}

/// The name the form sends for this field.
fn form_name(field: &Field, case: Option<&str>) -> syn::Result<String> {
    if let Some(name) = serde_value(&field.attrs, "rename")? {
        return Ok(name.value());
    }
    let Some(ident) = &field.ident else {
        return Ok(String::new());
    };
    let name = ident.unraw().to_string();
    let words = || name.split('_').filter(|word| !word.is_empty());
    let capital = |word: &str| {
        let mut letters = word.chars();
        letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        })
    };
    Ok(match case {
        Some("UPPERCASE" | "SCREAMING_SNAKE_CASE") => name.to_uppercase(),
        Some("kebab-case") => name.replace('_', "-"),
        Some("SCREAMING-KEBAB-CASE") => name.to_uppercase().replace('_', "-"),
        Some("PascalCase") => words().map(capital).collect(),
        Some("camelCase") => {
            let pascal: String = words().map(capital).collect();
            let mut letters = pascal.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_lowercase().chain(letters).collect()
            })
        }
        _ => name,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn expanded(source: &str) -> String {
        expand(source.parse().unwrap()).to_string().replace(' ', "")
    }

    #[test]
    fn fields_go_by_the_name_the_form_sends() {
        let out = expanded(
            r#"#[serde(rename_all = "camelCase", deny_unknown_fields)] struct F {
                #[validate(required)] first_name: String,
                #[serde(rename = "e-mail", default)] #[validate(email)] email: String,
                #[serde(rename(deserialize = "n"))] #[validate(range(min = 1))] nights: u8,
                untouched: String,
            }"#,
        );
        for name in ["\"firstName\"", "\"e-mail\"", "\"n\""] {
            assert!(out.contains(&format!("name:{name}")), "{name} in {out}");
        }
        assert!(!out.contains("untouched"));
    }

    #[test]
    fn only_an_option_may_be_left_empty() {
        let out = expanded("struct F { #[validate(email)] a: String }");
        assert!(out.contains("required:true"), "{out}");
        let out = expanded("struct F { #[validate(email)] a: Option<String> }");
        assert!(out.contains("required:false"), "{out}");
        let out = expanded("struct F { #[validate(required, email)] a: Option<String> }");
        assert!(out.contains("required:true"), "{out}");
    }

    #[test]
    fn whole_bounds_mean_whole_numbers() {
        let out = expanded("struct F { #[validate(range(min = -5, max = 5))] a: i8 }");
        assert!(out.contains("whole:true") && out.contains("-5"), "{out}");
        let out = expanded("struct F { #[validate(range(min = 0.0))] a: f32 }");
        assert!(out.contains("whole:false"), "{out}");
    }

    #[test]
    fn mistakes_are_errors_that_say_what_to_do() {
        for (source, message) in [
            ("enum F { A }", "is for the struct"),
            ("struct F(String);", "named fields"),
            (
                "struct F { #[validate(min = 1)] a: u8 }",
                "expected `required`",
            ),
            ("struct F { #[validate(length())] a: String }", "give `min`"),
            (
                "struct F { #[validate(length(min = 1.5))] a: String }",
                "whole number of characters",
            ),
            (
                "struct F { #[validate(range(min = 9, max = 1))] a: u8 }",
                "`max` is below `min`",
            ),
            (
                r#"struct F { #[validate(pattern = "(")] a: String }"#,
                "this pattern does not work",
            ),
            (
                r#"struct F { #[validate(message = "x")] a: String }"#,
                "add one next to it",
            ),
            (
                r#"struct F { #[validate(custom = f, message = "x")] a: String }"#,
                "returns its own message",
            ),
        ] {
            let out = expand(source.parse().unwrap()).to_string();
            assert!(out.contains(message), "{source}: {out}");
        }
    }
}
