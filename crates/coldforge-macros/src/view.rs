//! `view!`: JSX-like markup compiled to string building.
//!
//! Static markup is escaped and merged at compile time, so a view with no `{expr}` is a single
//! `push_str`. Every dynamic part is a trait call spanned on the user's expression, so a type
//! error points at the expression, not at the macro.

use std::collections::HashSet;

use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, format_ident, quote, quote_spanned};
use rstml::node::{
    KeyedAttribute, KeyedAttributeValue, Node, NodeAttribute, NodeBlock, NodeElement, NodeName,
};
use rstml::{Parser, ParserConfig};
use syn::spanned::Spanned;
use syn::{Expr, ExprLit, Lit, Stmt};

/// Elements that never have content or a closing tag.
const VOID_ELEMENTS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Elements whose text content is not HTML: literal text inside them is written unescaped.
const RAW_TEXT_ELEMENTS: [&str; 2] = ["script", "style"];

pub fn expand(input: TokenStream) -> TokenStream {
    let config = ParserConfig::new()
        .recover_block(true)
        .always_self_closed_elements(HashSet::from(VOID_ELEMENTS));
    let (nodes, diagnostics) = Parser::new(config).parse_recoverable(input).split_vec();

    let mut generator = Generator::default();
    for node in &nodes {
        generator.node(node, false);
    }
    let errors = diagnostics.into_iter().map(|d| d.emit_as_expr_tokens());
    let body = generator.finish();
    quote! {{
        #(#errors;)*
        #body
    }}
}

enum Op {
    Static(String),
    Code(TokenStream),
}

#[derive(Default)]
struct Generator {
    ops: Vec<Op>,
    errors: Vec<syn::Error>,
}

impl Generator {
    fn push_static(&mut self, html: &str) {
        if let Some(Op::Static(last)) = self.ops.last_mut() {
            last.push_str(html);
        } else {
            self.ops.push(Op::Static(html.to_owned()));
        }
    }

    fn push_code(&mut self, code: TokenStream) {
        self.ops.push(Op::Code(code));
    }

    fn error(&mut self, span: Span, message: impl std::fmt::Display) {
        self.errors.push(syn::Error::new(span, message));
    }

    fn finish(self) -> TokenStream {
        let capacity: usize = self
            .ops
            .iter()
            .map(|op| match op {
                Op::Static(html) => html.len(),
                Op::Code(_) => 16,
            })
            .sum();
        let ops = self.ops.into_iter().map(|op| match op {
            Op::Static(html) => quote! { __cf_out.raw(#html); },
            Op::Code(code) => code,
        });
        let errors = self.errors.into_iter().map(|e| e.to_compile_error());
        quote! {
            #(#errors)*
            let mut __cf_out = ::coldforge::__private::view::HtmlWriter::with_capacity(#capacity);
            #(#ops)*
            __cf_out.finish()
        }
    }

    fn node(&mut self, node: &Node, raw_text: bool) {
        match node {
            Node::Element(element) => self.element(element),
            Node::Fragment(fragment) => {
                for child in &fragment.children {
                    self.node(child, raw_text);
                }
            }
            Node::Text(text) => {
                let value = text.value_string();
                if raw_text {
                    self.push_static(&value);
                } else {
                    self.push_static(&escape(&value));
                }
            }
            Node::Block(block) => self.block(block),
            Node::Doctype(doctype) => {
                let value = doctype.value.to_token_stream_string();
                self.push_static(&format!("<!DOCTYPE {value}>"));
            }
            // Comments are for the author of the template, not the browser.
            Node::Comment(_) => {}
            Node::RawText(text) => self.error(
                text.span(),
                "text in `view!` must be a string literal: write \"text\" instead of text",
            ),
            // The default parser config has no custom nodes: rstml's `Infallible` cannot exist.
            Node::Custom(_) => {}
        }
    }

    fn block(&mut self, block: &NodeBlock) {
        let NodeBlock::ValidBlock(block) = block else {
            // rstml already reported the parse error inside the braces.
            return;
        };
        let expr = block_expr(block);
        let span = block.span();
        self.push_code(quote_spanned! {span=>
            ::coldforge::__private::view::Render::render(&#expr, &mut __cf_out);
        });
    }

    fn element(&mut self, element: &NodeElement<rstml::Infallible>) {
        if let Some(path) = component_path(element.name()) {
            self.component(element, path);
            return;
        }
        let name = match element.name() {
            NodeName::Block(block) => {
                self.error(block.span(), "dynamic tag names are not supported");
                return;
            }
            name => name.to_string(),
        };
        if !valid_html_name(&name) {
            self.error(
                element.name().span(),
                format!("`{name}` is not a valid tag name"),
            );
            return;
        }
        if !element.open_tag.generics.args.is_empty() {
            self.error(
                element.open_tag.generics.span(),
                "HTML elements take no generics",
            );
        }

        self.push_static("<");
        self.push_static(&name);
        for attribute in element.attributes() {
            self.attribute(attribute);
        }
        self.push_static(">");

        let is_void = VOID_ELEMENTS.contains(&name.as_str());
        if is_void {
            if let Some(child) = element.children.first() {
                self.error(
                    child.span(),
                    format!("<{name}> is a void element and cannot have content"),
                );
            }
            return;
        }

        let raw_text = RAW_TEXT_ELEMENTS.contains(&name.as_str());
        for child in &element.children {
            self.node(child, raw_text);
        }
        self.push_static("</");
        self.push_static(&name);
        self.push_static(">");
    }

    fn attribute(&mut self, attribute: &NodeAttribute) {
        let attribute = match attribute {
            NodeAttribute::Attribute(attribute) => attribute,
            NodeAttribute::Block(block) => {
                if let Some(expr) = spread_expr(block) {
                    let span = block.span();
                    self.push_code(quote_spanned! {span=>
                        ::coldforge::__private::view::SpreadAttributes::render_attributes(&#expr, &mut __cf_out);
                    });
                }
                return;
            }
        };
        let name = attribute.key.to_string();
        if !valid_attribute_name(&name) {
            self.error(
                attribute.key.span(),
                format!("`{name}` is not a valid attribute name"),
            );
            return;
        }
        match &attribute.possible_value {
            KeyedAttributeValue::None => {
                self.push_static(" ");
                self.push_static(&name);
            }
            KeyedAttributeValue::Binding(binding) => {
                self.error(
                    binding.span(),
                    "function bindings are not supported on elements",
                );
            }
            KeyedAttributeValue::Value(_) => {
                let Some(value) = attribute.value() else {
                    return;
                };
                match static_value(value) {
                    Some(text) => {
                        self.push_static(&format!(" {name}=\"{}\"", escape(&text)));
                    }
                    None => {
                        let expr = unwrap_block(value);
                        let span = value.span();
                        self.push_code(quote_spanned! {span=>
                            ::coldforge::__private::view::AttributeValue::render_attribute(
                                &#expr, #name, &mut __cf_out,
                            );
                        });
                    }
                }
            }
        }
    }

    fn component(&mut self, element: &NodeElement<rstml::Infallible>, path: &syn::ExprPath) {
        let mut props_path = path.path.clone();
        let Some(last) = props_path.segments.last_mut() else {
            return;
        };
        last.ident = format_ident!("{}Props", last.ident, span = last.ident.span());

        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        let mut spread = None;
        for attribute in element.attributes() {
            match attribute {
                NodeAttribute::Attribute(attribute) => {
                    if !seen.insert(attribute.key.to_string()) {
                        self.error(attribute.key.span(), "duplicate component prop");
                        continue;
                    }
                    if let Some(field) = self.prop(attribute) {
                        fields.push(field);
                    }
                }
                NodeAttribute::Block(block) => {
                    if spread.is_some() {
                        self.error(block.span(), "a component accepts only one props spread");
                    } else {
                        spread = spread_expr(block);
                    }
                }
            }
        }
        if !element.children.is_empty() {
            if seen.contains("children") {
                self.error(
                    element.name().span(),
                    "children were supplied both as a prop and as tag content",
                );
            }
            let mut children = Generator::default();
            for child in &element.children {
                children.node(child, false);
            }
            let body = children.finish();
            fields.push(quote! { .children({ #body }) });
        }

        let span = element.name().span();
        let builder = match spread {
            Some(props) => quote_spanned! {span=> (#props).__cf_builder_from() },
            None => quote_spanned! {span=> #props_path::__cf_builder() },
        };
        self.push_code(quote_spanned! {span=>
            __cf_out.view(#path(#builder #(#fields)* .__cf_build()));
        });
    }

    fn prop(&mut self, attribute: &KeyedAttribute) -> Option<TokenStream> {
        let NodeName::Path(key) = &attribute.key else {
            self.error(
                attribute.key.span(),
                "component props must be plain identifiers",
            );
            return None;
        };
        let Some(ident) = key.path.get_ident() else {
            self.error(
                attribute.key.span(),
                "component props must be plain identifiers",
            );
            return None;
        };
        let value = match &attribute.possible_value {
            // A string literal converts into the prop's type, so `title="Hi"` fills a `String`.
            // Anything else is passed as written: wrapping it in `Into::into` would break type
            // inference (`count={5}` would become an `i32`).
            KeyedAttributeValue::Value(_) => match attribute.value() {
                Some(Expr::Lit(ExprLit {
                    lit: Lit::Str(text),
                    ..
                })) => {
                    quote_spanned! {text.span()=> ::core::convert::Into::into(#text) }
                }
                // Struct field values need no parentheses (and must not get them: they would
                // trigger `unused_parens` in the user's crate).
                Some(Expr::Block(block)) if block.attrs.is_empty() && block.label.is_none() => {
                    match block.block.stmts.as_slice() {
                        [Stmt::Expr(expr, None)] => expr.to_token_stream(),
                        _ => block.block.to_token_stream(),
                    }
                }
                Some(value) => value.to_token_stream(),
                None => return None,
            },
            KeyedAttributeValue::None => quote_spanned! {ident.span()=> true },
            KeyedAttributeValue::Binding(binding) => {
                self.error(
                    binding.span(),
                    "function bindings are not supported on components",
                );
                return None;
            }
        };
        Some(quote_spanned! {ident.span()=> .#ident(#value) })
    }
}

/// `Some(path)` when the tag names a component: its last segment starts with a capital letter.
fn component_path(name: &NodeName) -> Option<&syn::ExprPath> {
    let NodeName::Path(path) = name else {
        return None;
    };
    let last = path.path.segments.last()?;
    last.ident
        .to_string()
        .starts_with(|c: char| c.is_ascii_uppercase())
        .then_some(path)
}

/// The text of a literal attribute value, which can be escaped at compile time.
fn static_value(expr: &Expr) -> Option<String> {
    let Expr::Lit(ExprLit { lit, .. }) = expr else {
        return None;
    };
    match lit {
        Lit::Str(s) => Some(s.value()),
        Lit::Int(i) => Some(i.base10_digits().to_owned()),
        Lit::Float(f) => Some(f.base10_digits().to_owned()),
        Lit::Char(c) => Some(c.value().to_string()),
        _ => None,
    }
}

/// `{expr}` becomes `(expr)` so a field access borrows instead of moving out of the block.
fn unwrap_block(expr: &Expr) -> TokenStream {
    match expr {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            block_expr(&block.block)
        }
        other => quote! { (#other) },
    }
}

fn spread_expr(block: &NodeBlock) -> Option<TokenStream> {
    let NodeBlock::ValidBlock(block) = block else {
        return None;
    };
    match block.stmts.as_slice() {
        [Stmt::Expr(Expr::Range(range), None)] if range.start.is_none() => {
            range.end.as_ref().map(|end| {
                let span = end.span();
                quote_spanned! {span=> (#end) }
            })
        }
        _ => Some(block_expr(block)),
    }
}

fn block_expr(block: &syn::Block) -> TokenStream {
    match block.stmts.as_slice() {
        [Stmt::Expr(expr, None)] => {
            let span = expr.span();
            quote_spanned! {span=> (#expr) }
        }
        _ => block.to_token_stream(),
    }
}

fn valid_html_name(name: &str) -> bool {
    !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ':')
}

fn valid_attribute_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| {
            !c.is_whitespace()
                && !c.is_control()
                && !matches!(c, '"' | '\'' | '>' | '/' | '=' | '<')
        })
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}
