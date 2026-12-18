//! `view!`: JSX-like markup compiled to string building on the server, and to hydration code in
//! WebAssembly.
//!
//! Server: static markup is escaped and merged at compile time, so a view with no `{expr}` is a
//! single `push_str`. Every dynamic part is a trait call spanned on the user's expression, so a
//! type error points at the expression, not at the macro. Inside an island the writer also wraps
//! each dynamic part in `<!--[-->` / `<!--]-->` markers (decided at run time: outside islands
//! the calls write nothing).
//!
//! WebAssembly (only ever compiled for an `#[island]` crate): the same markup becomes code that
//! walks the DOM the server rendered, stepping over static nodes and binding the dynamic ones:
//! reactive text, reactive attributes and `on:` event listeners. Expressions are evaluated
//! where they are written, as on the server.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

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

/// Attributes starting with this attach an event listener in an island: `on:click={handler}`.
const EVENT_PREFIX: &str = "on:";

/// `view!`: compile markup to the code that writes it on the server, and to the code that
/// hydrates it in WebAssembly.
pub fn expand(input: TokenStream) -> TokenStream {
    let config = ParserConfig::new()
        .recover_block(true)
        .always_self_closed_elements(HashSet::from(VOID_ELEMENTS));
    let (nodes, diagnostics) = Parser::new(config).parse_recoverable(input).split_vec();

    let mut generator = Generator::new(&Blocks::default());
    for node in &nodes {
        generator.node(node, false);
    }
    let errors = diagnostics.into_iter().map(|d| d.emit_as_expr_tokens());
    let server = generator.finish();
    let browser = hydrate_view(&nodes);
    quote! {{
        #(#errors;)*
        #[cfg(not(target_arch = "wasm32"))]
        let __cf_view = { #server };
        #[cfg(target_arch = "wasm32")]
        let __cf_view = #browser;
        __cf_view
    }}
}

/// The static HTML and the Rust code of one block: a `view!`, or the children of a component
/// tag inside it. `statics` has one more entry than `code`: the HTML before each part of code,
/// then the HTML after the last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Block {
    /// The HTML between the parts of code, escaped as written to the page.
    pub statics: Vec<String>,
    /// Each part of code, as text, with nested `view!`s and component children left out: they
    /// are blocks of their own.
    pub code: Vec<String>,
}

/// The blocks of one `view!`, numbered in the order their generators start: the `view!` itself
/// is 0, then the children of each component tag, outer before inner.
#[derive(Clone, Default)]
struct Blocks(Rc<RefCell<Vec<Block>>>);

impl Blocks {
    /// Number a new block.
    fn start(&self) -> usize {
        let mut blocks = self.0.borrow_mut();
        blocks.push(Block::default());
        blocks.len() - 1
    }
}

/// Parse a `view!`'s content into its blocks, as the macro compiles it. `Err` when the markup
/// does not compile.
pub(crate) fn blocks(input: TokenStream) -> Result<Vec<Block>, String> {
    let config = ParserConfig::new()
        .recover_block(true)
        .always_self_closed_elements(HashSet::from(VOID_ELEMENTS));
    let (nodes, diagnostics) = Parser::new(config).parse_recoverable(input).split_vec();
    if !diagnostics.is_empty() {
        return Err("the markup does not parse".to_owned());
    }
    let blocks = Blocks::default();
    let mut generator = Generator::new(&blocks);
    for node in &nodes {
        generator.node(node, false);
    }
    if let Some(error) = generator.errors.first() {
        return Err(error.to_string());
    }
    let _ = generator.finish();
    let blocks = blocks.0.borrow().clone();
    Ok(blocks)
}

enum Op {
    Static(String),
    /// Code, and its fingerprint: what must stay the same for new HTML around it to be used
    /// without recompiling.
    Code(TokenStream, String),
}

struct Generator {
    ops: Vec<Op>,
    errors: Vec<syn::Error>,
    /// Every block of this `view!`, shared with nested generators.
    blocks: Blocks,
    /// This generator's block.
    index: usize,
}

/// The text of `code`, with the content of every `view!` inside left out.
fn fingerprint(code: &TokenStream) -> String {
    use proc_macro2::TokenTree;
    let tokens: Vec<TokenTree> = code.clone().into_iter().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < tokens.len() {
        match (&tokens[i], tokens.get(i + 1), tokens.get(i + 2)) {
            (TokenTree::Ident(name), Some(TokenTree::Punct(bang)), Some(TokenTree::Group(_)))
                if name == "view" && bang.as_char() == '!' =>
            {
                out.push_str("view ! { } ");
                i += 3;
            }
            (TokenTree::Group(group), _, _) => {
                let (open, close) = match group.delimiter() {
                    proc_macro2::Delimiter::Parenthesis => ("(", ")"),
                    proc_macro2::Delimiter::Brace => ("{", "}"),
                    proc_macro2::Delimiter::Bracket => ("[", "]"),
                    proc_macro2::Delimiter::None => ("", ""),
                };
                out.push_str(open);
                out.push(' ');
                out.push_str(&fingerprint(&group.stream()));
                out.push_str(close);
                out.push(' ');
                i += 1;
            }
            (token, _, _) => {
                out.push_str(&token.to_string());
                out.push(' ');
                i += 1;
            }
        }
    }
    out
}

impl Generator {
    fn new(blocks: &Blocks) -> Self {
        Self {
            ops: Vec::new(),
            errors: Vec::new(),
            blocks: blocks.clone(),
            index: blocks.start(),
        }
    }

    fn push_static(&mut self, html: &str) {
        if let Some(Op::Static(last)) = self.ops.last_mut() {
            last.push_str(html);
        } else {
            self.ops.push(Op::Static(html.to_owned()));
        }
    }

    fn push_code(&mut self, code: TokenStream) {
        let print = fingerprint(&code);
        self.ops.push(Op::Code(code, print));
    }

    fn error(&mut self, span: Span, message: impl std::fmt::Display) {
        self.errors.push(syn::Error::new(span, message));
    }

    /// The code that writes this block. In debug builds each piece of static HTML can be
    /// replaced while the app runs: `coldforge dev` hands it new pieces when an edit changes
    /// only them. The `view!` is known by where it is written.
    fn finish(self) -> TokenStream {
        let capacity: usize = self
            .ops
            .iter()
            .map(|op| match op {
                Op::Static(html) => html.len(),
                Op::Code(..) => 16,
            })
            .sum();
        // Static HTML before each part of code, and after the last.
        let mut block = Block::default();
        let mut statics = vec![String::new()];
        let mut steps = Vec::new();
        for op in self.ops {
            match op {
                Op::Static(html) => {
                    if let Some(last) = statics.last_mut() {
                        last.push_str(&html);
                    }
                }
                Op::Code(code, print) => {
                    steps.push(code);
                    block.code.push(print);
                    statics.push(String::new());
                }
            }
        }
        let count = statics.len();
        let mut pieces: Vec<TokenStream> = statics
            .iter()
            .enumerate()
            .map(|(i, html)| {
                quote! {
                    __cf_out.raw(::coldforge::__private::view::hot::piece(&__cf_hot, #i, #html));
                }
            })
            .collect();
        let last = pieces.pop();
        block.statics = statics;
        let index = self.index;
        self.blocks.0.borrow_mut()[index] = block;
        let errors = self.errors.into_iter().map(|e| e.to_compile_error());
        quote! {
            #(#errors)*
            #[cfg(debug_assertions)]
            let __cf_hot = ::coldforge::__private::view::hot::template(
                ::core::concat!(::core::file!(), ":", ::core::line!(), ":", ::core::column!()),
                #index,
                #count,
            );
            #[cfg(not(debug_assertions))]
            let __cf_hot = ::coldforge::__private::view::hot::Template::NONE;
            let mut __cf_out = ::coldforge::__private::view::HtmlWriter::with_capacity(#capacity);
            #(#pieces #steps)*
            #last
            __cf_out.finish()
        }
    }

    fn node(&mut self, node: &Node, raw_text: bool) {
        match node {
            Node::Element(element) if raw_text => self.error(
                element.span(),
                "only string literals can go inside `<script>` and `<style>`",
            ),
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
            Node::Block(block) => self.block(block, raw_text),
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

    fn block(&mut self, block: &NodeBlock, raw_text: bool) {
        if raw_text {
            // Inside `<script>` and `<style>` escaping does not help: the text is code. Escaped
            // input cannot close the element, but it is still run, so it is refused outright.
            self.error(
                block.span(),
                concat!(
                    "dynamic content cannot go inside `<script>` or `<style>`: the text would ",
                    "run as code, and HTML escaping does not stop that. Put the value in a ",
                    "`data-` attribute and read it with `dataset`, or pass it to an island as ",
                    "a prop",
                ),
            );
            return;
        }
        let NodeBlock::ValidBlock(block) = block else {
            // rstml already reported the parse error inside the braces.
            return;
        };
        let span = block.span();
        // A closure renders its current value; in the browser it is what makes the part reactive.
        let value = match closure(block) {
            Some(closure) => quote_spanned! {span=> ::coldforge::__private::view::call(#closure) },
            None => block_expr(block),
        };
        self.push_code(quote_spanned! {span=>
            __cf_out.dynamic_start();
            ::coldforge::__private::view::Render::render(&#value, &mut __cf_out);
            __cf_out.dynamic_end();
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
        if name == "textarea" {
            self.textarea(element);
        } else if name == "table" {
            for part in table_parts(&element.children) {
                match part {
                    TablePart::Rows(rows) => {
                        self.push_static("<tbody>");
                        for row in rows {
                            self.node(row, false);
                        }
                        self.push_static("</tbody>");
                    }
                    TablePart::Other(node) => self.node(node, false),
                }
            }
        } else {
            for child in &element.children {
                self.node(child, raw_text);
            }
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
        if let Some(event) = name.strip_prefix(EVENT_PREFIX) {
            self.event(attribute, event);
            return;
        }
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
                        let span = value.span();
                        let expr = match value_closure(value) {
                            Some(closure) => {
                                quote_spanned! {span=> ::coldforge::__private::view::call(#closure) }
                            }
                            None => unwrap_block(value),
                        };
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

    /// A `<textarea>`'s content is its value: the browser reads it as text, so a dynamic part
    /// is written without markers (they would show in the field), and an island binds it as the
    /// `value` property instead.
    fn textarea(&mut self, element: &NodeElement<rstml::Infallible>) {
        match textarea_content(&element.children) {
            Ok(TextareaContent::Text(nodes)) => {
                for node in nodes {
                    self.node(node, false);
                }
            }
            Ok(TextareaContent::Value(block)) => {
                let span = block.span();
                let value = match closure(block) {
                    Some(closure) => {
                        quote_spanned! {span=> ::coldforge::__private::view::call(#closure) }
                    }
                    None => block_expr(block),
                };
                self.push_code(quote_spanned! {span=>
                    ::coldforge::__private::view::Render::render(&#value, &mut __cf_out);
                });
            }
            Err(span) => self.error(span, TEXTAREA_MIXED),
        }
    }

    /// `on:click={handler}`: nothing in the HTML. The handler is still type-checked, so it
    /// fails the server build too when it does not compile.
    fn event(&mut self, attribute: &KeyedAttribute, event: &str) {
        if !valid_event_name(event) {
            self.error(
                attribute.key.span(),
                format!("`{event}` is not a valid event name"),
            );
            return;
        }
        let Some(value) = attribute.value() else {
            self.error(
                attribute.key.span(),
                "an event attribute needs a handler: on:click={move |_| ...}",
            );
            return;
        };
        let span = value.span();
        let handler = argument(value);
        self.push_code(quote_spanned! {span=>
            let _ = ::coldforge::__private::island::event(#handler);
        });
    }

    fn component(&mut self, element: &NodeElement<rstml::Infallible>, path: &syn::ExprPath) {
        let mut errors = Vec::new();
        let children = (!element.children.is_empty()).then(|| {
            let mut children = Generator::new(&self.blocks);
            let index = children.index;
            for child in &element.children {
                children.node(child, false);
            }
            (index, children.finish())
        });
        // The children are a block of their own: the code around them is the call without them.
        let print = component_call(
            element,
            path,
            children
                .as_ref()
                .map(|(index, _)| quote! { __cf_block(#index) }),
            &mut Vec::new(),
        )
        .map(|call| fingerprint(&call))
        .unwrap_or_default();
        let call = component_call(element, path, children.map(|(_, body)| body), &mut errors);
        self.errors.extend(errors);
        let Some(call) = call else {
            return;
        };
        let span = element.name().span();
        self.ops.push(Op::Code(
            quote_spanned! {span=>
                __cf_out.dynamic_start();
                __cf_out.view(#call);
                __cf_out.dynamic_end();
            },
            print,
        ));
    }
}

/// The call that renders a component tag: `Card(CardProps::__cf_builder().title(..).__cf_build())`.
/// `children` is the view built from the tag's content, if it has any.
fn component_call(
    element: &NodeElement<rstml::Infallible>,
    path: &syn::ExprPath,
    children: Option<TokenStream>,
    errors: &mut Vec<syn::Error>,
) -> Option<TokenStream> {
    let mut props_path = path.path.clone();
    let last = props_path.segments.last_mut()?;
    let action_form = last.ident == "ActionForm";
    if last.ident == "JsIsland" {
        check_js_island(element, errors);
    }
    last.ident = format_ident!("{}Props", last.ident, span = last.ident.span());

    let mut fields = Vec::new();
    let mut seen = HashSet::new();
    let mut spread = None;
    for attribute in element.attributes() {
        match attribute {
            NodeAttribute::Attribute(attribute) => {
                if !seen.insert(attribute.key.to_string()) {
                    errors.push(syn::Error::new(
                        attribute.key.span(),
                        "duplicate component prop",
                    ));
                    continue;
                }
                match prop(attribute, action_form) {
                    Ok(Some(field)) => fields.push(field),
                    Ok(None) => {}
                    Err(error) => errors.push(error),
                }
            }
            NodeAttribute::Block(block) => {
                if spread.is_some() {
                    errors.push(syn::Error::new(
                        block.span(),
                        "a component accepts only one props spread",
                    ));
                } else {
                    spread = spread_expr(block);
                }
            }
        }
    }
    if let Some(body) = children {
        if seen.contains("children") {
            errors.push(syn::Error::new(
                element.name().span(),
                "children were supplied both as a prop and as tag content",
            ));
        }
        fields.push(quote! { .children({ #body }) });
    }

    let span = element.name().span();
    let builder = match spread {
        Some(props) => quote_spanned! {span=> (#props).__cf_builder_from() },
        None => quote_spanned! {span=> #props_path::__cf_builder() },
    };
    Some(quote_spanned! {span=> #path(#builder #(#fields)* .__cf_build()) })
}

/// `<JsIsland>`: the build finds components by reading the source, so `src` (and `load`, which
/// the loader reads) must be string literals, and `src` must name something it can bundle.
fn check_js_island(element: &NodeElement<rstml::Infallible>, errors: &mut Vec<syn::Error>) {
    let literal = |key: &str| {
        element
            .attributes()
            .iter()
            .find_map(|attribute| match attribute {
                NodeAttribute::Attribute(attribute) if attribute.key.to_string() == key => {
                    Some(match attribute.value() {
                        Some(Expr::Lit(ExprLit {
                            lit: Lit::Str(text),
                            ..
                        })) => Ok(text.clone()),
                        _ => Err(attribute.key.span()),
                    })
                }
                _ => None,
            })
    };
    match literal("src") {
        None => errors.push(syn::Error::new(
            element.name().span(),
            "a JsIsland needs `src`, the component it mounts: \
             `src=\"package:Export\"` or `src=\"./js/File.jsx\"`",
        )),
        Some(Err(span)) => errors.push(syn::Error::new(
            span,
            "`src` must be a string literal: the build finds the components to bundle by \
             reading the source",
        )),
        Some(Ok(src)) => {
            if let Err(error) = coldforge_bridge::spec::parse(&src.value()) {
                errors.push(syn::Error::new(src.span(), error));
            }
        }
    }
    match literal("load") {
        Some(Err(span)) => errors.push(syn::Error::new(
            span,
            "`load` must be a string literal: \"now\", \"visible\", \"idle\" or \"interaction\"",
        )),
        Some(Ok(load))
            if !["now", "visible", "idle", "interaction"].contains(&load.value().as_str()) =>
        {
            errors.push(syn::Error::new(
                load.span(),
                "`load` is \"now\", \"visible\", \"idle\" or \"interaction\"",
            ));
        }
        _ => {}
    }
}

/// The builder call for one prop. `action_form` says the component is `ActionForm`, whose
/// `action` takes a function marked `#[action]`: a string there is passed as written, so it meets
/// the "is not an action" error instead of an unsolvable `Into::into`.
fn prop(attribute: &KeyedAttribute, action_form: bool) -> syn::Result<Option<TokenStream>> {
    let not_ident = || {
        syn::Error::new(
            attribute.key.span(),
            "component props must be plain identifiers",
        )
    };
    let NodeName::Path(key) = &attribute.key else {
        return Err(not_ident());
    };
    let Some(ident) = key.path.get_ident() else {
        return Err(not_ident());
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
                if action_form && ident == "action" {
                    text.to_token_stream()
                } else {
                    quote_spanned! {text.span()=> ::core::convert::Into::into(#text) }
                }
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
            None => return Ok(None),
        },
        KeyedAttributeValue::None => quote_spanned! {ident.span()=> true },
        KeyedAttributeValue::Binding(binding) => {
            return Err(syn::Error::new(
                binding.span(),
                "function bindings are not supported on components",
            ));
        }
    };
    Ok(Some(quote_spanned! {ident.span()=> .#ident(#value) }))
}

/// The browser side of a view: an expression of the island `View` type that hydrates `nodes`.
///
/// Errors are not reported here: the server side reports the same ones, and is always
/// compiled first.
fn hydrate_view(nodes: &[Node]) -> TokenStream {
    let mut hydrator = Hydrator::default();
    let items = hydrator.items(nodes);
    let steps = steps(&items, false);
    let evals = hydrator.evals;
    let mut markup = String::new();
    static_markup(nodes, false, &mut markup);
    quote! {{
        #(#evals)*
        ::coldforge::__private::island::View::new(#markup, move |__cf_c: ::coldforge::__private::island::dom::Cursor| {
            use ::coldforge::__private::island::dom as __cf_dom;
            #steps
            ::core::result::Result::Ok(__cf_c)
        })
    }}
}

/// The DOM nodes a view produces, as far as hydration needs to know them.
enum Item {
    /// Static text: one text node.
    Text,
    /// An element; `dynamic` when it or anything inside it needs binding.
    Element {
        attributes: Vec<proc_macro2::Ident>,
        events: Vec<(String, proc_macro2::Ident)>,
        children: Vec<Item>,
        dynamic: bool,
    },
    /// A dynamic part between markers, bound with the prepared value in this variable.
    Block(proc_macro2::Ident),
}

impl Item {
    fn dynamic(&self) -> bool {
        match self {
            Item::Text => false,
            Item::Element { dynamic, .. } => *dynamic,
            Item::Block(_) => true,
        }
    }
}

#[derive(Default)]
struct Hydrator {
    /// `let` statements evaluating every expression in the view, in source order.
    evals: Vec<TokenStream>,
}

impl Hydrator {
    fn variable(&mut self) -> proc_macro2::Ident {
        format_ident!("__cf_d{}", self.evals.len())
    }

    fn items(&mut self, nodes: &[Node]) -> Vec<Item> {
        let mut flat = Vec::new();
        flatten(nodes, &mut flat);
        self.items_of(flat)
    }

    /// The children of a `<table>`: rows written straight inside it are in the `<tbody>` the
    /// browser puts around them, as the server writes it.
    fn table_items(&mut self, nodes: &[Node]) -> Vec<Item> {
        let mut items = Vec::new();
        let mut others = Vec::new();
        for part in table_parts(nodes) {
            match part {
                TablePart::Other(node) => others.push(node),
                TablePart::Rows(rows) => {
                    items.extend(self.items_of(std::mem::take(&mut others)));
                    let children = self.items_of(rows);
                    let dynamic = children.iter().any(Item::dynamic);
                    items.push(Item::Element {
                        attributes: Vec::new(),
                        events: Vec::new(),
                        children,
                        dynamic,
                    });
                }
            }
        }
        items.extend(self.items_of(others));
        items
    }

    fn items_of(&mut self, flat: Vec<&Node>) -> Vec<Item> {
        let mut items = Vec::new();
        // Adjacent text, with only comments between, is one text node in the browser.
        let mut text = String::new();
        for node in flat {
            if let Node::Text(literal) = node {
                text.push_str(&literal.value_string());
                continue;
            }
            if !text.is_empty() {
                items.push(Item::Text);
                text.clear();
            }
            match node {
                Node::Element(element) => {
                    if let Some(item) = self.element(element) {
                        items.push(item);
                    }
                }
                Node::Block(NodeBlock::ValidBlock(block)) => {
                    let variable = self.variable();
                    let span = block.span();
                    let value = match closure(block) {
                        Some(closure) => quote_spanned! {span=>
                            ::coldforge::__private::island::reactive(#closure)
                        },
                        None => block_argument(block),
                    };
                    self.evals.push(quote_spanned! {span=>
                        let #variable = ::coldforge::__private::island::dom::Hydrate::prepare(#value);
                    });
                    items.push(Item::Block(variable));
                }
                // Doctypes, raw text and invalid blocks render nothing an island can contain
                // (and the server side already reported the errors).
                _ => {}
            }
        }
        if !text.is_empty() {
            items.push(Item::Text);
        }
        items
    }

    fn element(&mut self, element: &NodeElement<rstml::Infallible>) -> Option<Item> {
        if let Some(path) = component_path(element.name()) {
            let children = (!element.children.is_empty()).then(|| hydrate_view(&element.children));
            let call = component_call(element, path, children, &mut Vec::new())?;
            let variable = self.variable();
            let span = element.name().span();
            self.evals.push(quote_spanned! {span=>
                let #variable = ::coldforge::__private::island::dom::Hydrate::prepare(#call);
            });
            return Some(Item::Block(variable));
        }
        let name = match element.name() {
            NodeName::Block(_) => return None,
            name => name.to_string(),
        };
        let mut attributes = Vec::new();
        let mut events = Vec::new();
        for attribute in element.attributes() {
            let attribute = match attribute {
                NodeAttribute::Attribute(attribute) => attribute,
                NodeAttribute::Block(block) => {
                    // Spread attributes are in the server's HTML; a created element gets them
                    // copied on.
                    if let Some(expr) = spread_expr(block) {
                        let variable = self.variable();
                        let span = block.span();
                        self.evals.push(quote_spanned! {span=>
                            let #variable = ::coldforge::__private::island::dom::spread(&#expr);
                        });
                        attributes.push(variable);
                    }
                    continue;
                }
            };
            let key = attribute.key.to_string();
            let Some(value) = attribute.value() else {
                continue;
            };
            if let Some(event) = key.strip_prefix(EVENT_PREFIX) {
                let variable = self.variable();
                let span = value.span();
                let handler = argument(value);
                self.evals.push(quote_spanned! {span=>
                    let #variable = ::coldforge::__private::island::event(#handler);
                });
                events.push((event.to_owned(), variable));
                continue;
            }
            if static_value(value).is_some() {
                continue;
            }
            let variable = self.variable();
            let span = value.span();
            let value = match value_closure(value) {
                Some(closure) => quote_spanned! {span=>
                    ::coldforge::__private::island::reactive(#closure)
                },
                None => argument(value),
            };
            self.evals.push(quote_spanned! {span=>
                let #variable =
                    ::coldforge::__private::island::dom::HydrateAttribute::prepare(#value, #key);
            });
            attributes.push(variable);
        }
        let children = if VOID_ELEMENTS.contains(&name.as_str())
            || RAW_TEXT_ELEMENTS.contains(&name.as_str())
        {
            Vec::new()
        } else if name == "textarea" {
            // Its text is its value, bound as the `value` property: no nodes to walk.
            if let Ok(TextareaContent::Value(block)) = textarea_content(&element.children) {
                let variable = self.variable();
                let span = block.span();
                let value = match closure(block) {
                    Some(closure) => quote_spanned! {span=>
                        ::coldforge::__private::island::reactive(#closure)
                    },
                    None => block_argument(block),
                };
                self.evals.push(quote_spanned! {span=>
                    let #variable =
                        ::coldforge::__private::island::dom::HydrateAttribute::prepare(#value, "value");
                });
                attributes.push(variable);
            }
            Vec::new()
        } else if name == "table" {
            self.table_items(&element.children)
        } else {
            self.items(&element.children)
        };
        let dynamic =
            !attributes.is_empty() || !events.is_empty() || children.iter().any(Item::dynamic);
        Some(Item::Element {
            attributes,
            events,
            children,
            dynamic,
        })
    }
}

/// The markup a view creates in the browser: what the server writes for it, with every
/// dynamic part (a `{block}` or a component) an empty pair of markers, and every attribute
/// written with braces left out. The parts fill their markers, and the attributes are set,
/// when the view is created.
fn static_markup(nodes: &[Node], raw_text: bool, out: &mut String) {
    for node in nodes {
        match node {
            Node::Element(element) => {
                if component_path(element.name()).is_some() {
                    out.push_str("<!--[--><!--]-->");
                    continue;
                }
                let name = match element.name() {
                    NodeName::Block(_) => continue,
                    name => name.to_string(),
                };
                out.push('<');
                out.push_str(&name);
                for attribute in element.attributes() {
                    let NodeAttribute::Attribute(attribute) = attribute else {
                        continue;
                    };
                    let key = attribute.key.to_string();
                    if key.starts_with(EVENT_PREFIX) {
                        continue;
                    }
                    match &attribute.possible_value {
                        KeyedAttributeValue::None => {
                            out.push(' ');
                            out.push_str(&key);
                        }
                        KeyedAttributeValue::Value(_) => {
                            if let Some(text) = attribute.value().and_then(static_value) {
                                out.push_str(&format!(" {key}=\"{}\"", escape(&text)));
                            }
                        }
                        KeyedAttributeValue::Binding(_) => {}
                    }
                }
                out.push('>');
                if VOID_ELEMENTS.contains(&name.as_str()) {
                    continue;
                }
                let raw = RAW_TEXT_ELEMENTS.contains(&name.as_str());
                if name == "textarea" {
                    // A `{value}` is set as the `value` property once the element exists.
                    if let Ok(TextareaContent::Text(nodes)) = textarea_content(&element.children) {
                        for node in nodes {
                            static_markup(std::slice::from_ref(node), false, out);
                        }
                    }
                } else if name == "table" {
                    for part in table_parts(&element.children) {
                        match part {
                            TablePart::Rows(rows) => {
                                out.push_str("<tbody>");
                                for row in rows {
                                    static_markup(std::slice::from_ref(row), false, out);
                                }
                                out.push_str("</tbody>");
                            }
                            TablePart::Other(node) => {
                                static_markup(std::slice::from_ref(node), false, out);
                            }
                        }
                    }
                } else {
                    static_markup(&element.children, raw, out);
                }
                out.push_str("</");
                out.push_str(&name);
                out.push('>');
            }
            Node::Fragment(fragment) => static_markup(&fragment.children, raw_text, out),
            Node::Text(text) => {
                let value = text.value_string();
                if raw_text {
                    out.push_str(&value);
                } else {
                    out.push_str(&escape(&value));
                }
            }
            Node::Block(_) => out.push_str("<!--[--><!--]-->"),
            Node::Doctype(_) | Node::Comment(_) | Node::RawText(_) | Node::Custom(_) => {}
        }
    }
}

const TEXTAREA_MIXED: &str = "a <textarea> holds its text as one value: write either text \
                              literals or a single {value} inside it, such as \
                              <textarea>{format!(\"...\")}</textarea>";

/// What a `<textarea>` holds.
enum TextareaContent<'a> {
    /// Only text literals (or nothing): static.
    Text(Vec<&'a Node>),
    /// One `{value}`: its text is the field's value.
    Value(&'a syn::Block),
}

/// The content of a `<textarea>`, or the span of its first child when it mixes text with a
/// value, or holds elements, which a textarea cannot.
fn textarea_content(children: &[Node]) -> Result<TextareaContent<'_>, Span> {
    let mut flat = Vec::new();
    flatten(children, &mut flat);
    if let [Node::Block(NodeBlock::ValidBlock(block))] = flat.as_slice() {
        return Ok(TextareaContent::Value(block));
    }
    if flat
        .iter()
        .all(|node| matches!(node, Node::Text(_) | Node::Block(NodeBlock::Invalid { .. })))
    {
        return Ok(TextareaContent::Text(flat));
    }
    Err(flat
        .first()
        .map_or_else(Span::call_site, |node| node.span()))
}

/// A child of a `<table>`, with rows written straight inside it grouped.
enum TablePart<'a> {
    /// `<tr>`s next to each other: the browser puts them in a `<tbody>` of their own.
    Rows(Vec<&'a Node>),
    /// Anything else, as it is.
    Other(&'a Node),
}

/// The children of a `<table>`, as the browser's parser nests them: each run of `<tr>`
/// written straight inside it is in an implied `<tbody>`.
fn table_parts(children: &[Node]) -> Vec<TablePart<'_>> {
    let mut flat = Vec::new();
    flatten(children, &mut flat);
    let mut parts: Vec<TablePart<'_>> = Vec::new();
    for node in flat {
        let row = matches!(node, Node::Element(element) if element.name().to_string() == "tr");
        match parts.last_mut() {
            Some(TablePart::Rows(rows)) if row => rows.push(node),
            _ if row => parts.push(TablePart::Rows(vec![node])),
            _ => parts.push(TablePart::Other(node)),
        }
    }
    parts
}

/// Fragments flattened and comments dropped: the sibling nodes the server writes, in order.
fn flatten<'a>(nodes: &'a [Node], out: &mut Vec<&'a Node>) {
    for node in nodes {
        match node {
            Node::Fragment(fragment) => flatten(&fragment.children, out),
            Node::Comment(_) => {}
            node => out.push(node),
        }
    }
}

/// Code that walks `items` from the cursor `__cf_c`, leaving `__cf_c` after them. Inside an
/// element (`inner`), walking stops after the last dynamic item: nothing later needs the cursor.
fn steps(items: &[Item], inner: bool) -> TokenStream {
    let needed = if inner {
        items
            .iter()
            .rposition(Item::dynamic)
            .map_or(0, |last| last + 1)
    } else {
        items.len()
    };
    let steps = items.iter().take(needed).map(|item| match item {
        Item::Text => quote! { let __cf_c = __cf_dom::text(__cf_c)?; },
        Item::Element { dynamic: false, .. } => quote! { let __cf_c = __cf_dom::skip(__cf_c)?; },
        Item::Element {
            attributes,
            events,
            children,
            ..
        } => {
            let events = events.iter().map(|(event, handler)| {
                quote! { __cf_dom::on(&__cf_el, #event, #handler); }
            });
            let children = children.iter().any(Item::dynamic).then(|| {
                let steps = steps(children, true);
                quote! {
                    let __cf_c = __cf_dom::first_child(&__cf_el);
                    #steps
                    let _ = __cf_c;
                }
            });
            quote! {
                let __cf_c = {
                    let __cf_el = __cf_dom::element(&__cf_c)?;
                    #(__cf_dom::attr(&__cf_el, #attributes);)*
                    #(#events)*
                    #children
                    __cf_dom::next(&__cf_el)
                };
            }
        }
        Item::Block(part) => quote! { let __cf_c = __cf_dom::block(__cf_c, #part)?; },
    });
    quote! { #(#steps)* }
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

/// The closure in `{move || ...}`, which makes a part reactive in an island.
fn closure(block: &syn::Block) -> Option<&syn::ExprClosure> {
    match block.stmts.as_slice() {
        [Stmt::Expr(Expr::Closure(closure), None)] if closure.inputs.is_empty() => Some(closure),
        _ => None,
    }
}

/// The closure in an attribute value `name={move || ...}`.
fn value_closure(value: &Expr) -> Option<&syn::ExprClosure> {
    match value {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            closure(&block.block)
        }
        Expr::Closure(closure) if closure.inputs.is_empty() => Some(closure),
        _ => None,
    }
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

/// `{expr}` as a function argument: the bare expression, which needs no parentheses there.
fn argument(expr: &Expr) -> TokenStream {
    match expr {
        Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() => {
            block_argument(&block.block)
        }
        other => other.to_token_stream(),
    }
}

fn block_argument(block: &syn::Block) -> TokenStream {
    match block.stmts.as_slice() {
        [Stmt::Expr(expr, None)] => expr.to_token_stream(),
        _ => block.to_token_stream(),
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

fn valid_event_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn markup(tokens: TokenStream) -> String {
        let config = ParserConfig::new().always_self_closed_elements(HashSet::from(VOID_ELEMENTS));
        let nodes = Parser::new(config)
            .parse_simple(tokens)
            .unwrap_or_else(|error| panic!("{error}"));
        let mut out = String::new();
        static_markup(&nodes, false, &mut out);
        out
    }

    #[test]
    fn created_markup_keeps_static_parts_and_leaves_dynamic_ones_empty() {
        assert_eq!(
            markup(quote! {
                <li class="row" data-id={id} hidden on:click={handler} {..extra}>
                    "Tom & " {name} <br/>
                    <Badge label="new" />
                    <>"a" "b"</>
                    <!-- "for the author" -->
                </li>
            }),
            "<li class=\"row\" hidden>Tom &amp; <!--[--><!--]--><br><!--[--><!--]-->ab</li>"
        );
    }

    #[test]
    fn created_markup_does_not_escape_script_and_style() {
        assert_eq!(
            markup(quote! { <style>"a > b {}"</style><p>"a > b"</p> }),
            "<style>a > b {}</style><p>a &gt; b</p>"
        );
    }
}
