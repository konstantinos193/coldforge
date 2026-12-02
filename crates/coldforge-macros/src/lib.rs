//! Procedural macros for Coldforge: `view!`, `#[page]`, `#[layout]` and `#[component]`.
//!
//! Use them through the `coldforge` crate (`use coldforge::prelude::*`), not directly: the
//! generated code refers to `::coldforge`.

use proc_macro::TokenStream;

mod component;
mod segment;
mod view;

/// Write HTML with JSX-like markup and get a `View`.
///
/// ```ignore
/// view! {
///     <h1 class="title">{room.name}</h1>
///     <p>"Sleeps " {room.beds}</p>
///     <Card title="Details">"Children go here"</Card>
/// }
/// ```
///
/// - Text goes in string literals: `<p>"Hello"</p>`.
/// - `{expr}` renders any `Render` value, escaped. Use `Html::trusted` for raw markup.
/// - `attr={expr}` takes any `AttributeValue`: `true` and `false` add or drop the attribute.
/// - A capitalised tag is a `#[component]` call.
/// - Conditionals and loops are plain Rust inside `{}`, returning views, `Option`s or `Vec`s.
#[proc_macro]
pub fn view(input: TokenStream) -> TokenStream {
    view::expand(input.into()).into()
}

/// Turn a function into a page: the content for one route.
///
/// Arguments are Axum extractors that work on request parts (`Path`, `Query`, `State`,
/// headers, cookies). It returns a `View` or a `Result<View, E>` where `E` turns into a response.
#[proc_macro_attribute]
pub fn page(args: TokenStream, item: TokenStream) -> TokenStream {
    segment::expand(segment::Kind::Page, args.into(), item.into()).into()
}

/// Turn a function into a layout that wraps every page below its folder.
///
/// Same as `#[page]`, plus it must take `children: Children` and render `{children}` once.
#[proc_macro_attribute]
pub fn layout(args: TokenStream, item: TokenStream) -> TokenStream {
    segment::expand(segment::Kind::Layout, args.into(), item.into()).into()
}

/// Turn a function into a component usable as a tag in `view!`.
///
/// Each argument becomes a prop, and a `children: View` argument receives the tag's content.
/// `fn Card(title: String, children: View) -> View` is used as
/// `<Card title="Hi">"content"</Card>`.
#[proc_macro_attribute]
pub fn component(args: TokenStream, item: TokenStream) -> TokenStream {
    component::expand(args.into(), item.into()).into()
}
