//! Procedural macros for Coldforge: `view!`, `#[page]`, `#[layout]`, `#[action]`,
//! `#[component]` and `#[island]`.
//!
//! Use them through the `coldforge` crate (`use coldforge::prelude::*`), not directly: the
//! generated code refers to `::coldforge`.

use proc_macro::TokenStream;

mod action;
mod asset;
mod component;
mod island;
mod props;
mod segment;
mod validate;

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
/// - In an `#[island]`, `{signal}`, `{memo}` and `{move || ...}` update in the browser, as do
///   attribute values written the same way, and `on:click={handler}` attaches a listener.
///   Elsewhere a closure renders once and `on:` does not compile.
#[proc_macro]
pub fn view(input: TokenStream) -> TokenStream {
    coldforge_markup::expand(input.into()).into()
}

/// The content-hashed URL of a file in `public/`, checked at compile time.
///
/// ```ignore
/// view! { <img src={asset!("/images/card.png")} alt="" /> }
/// ```
///
/// Gives `"/images/card.<hash>.png"`, where the hash is the start of the file's SHA-256. The
/// server answers that URL with a year-long, immutable cache; the plain URL stays served and
/// revalidates. A missing file is a compile error.
#[proc_macro]
pub fn asset(input: TokenStream) -> TokenStream {
    asset::expand(input.into()).into()
}

/// Turn a function into a page: the content for one route.
///
/// Arguments are Axum extractors that work on request parts (`Path`, `Query`, `State`,
/// headers, cookies). It returns a `View` or a `Result<View, E>` where `E` turns into a response.
#[proc_macro_attribute]
pub fn page(args: TokenStream, item: TokenStream) -> TokenStream {
    segment::expand(segment::Kind::Page, args.into(), item.into()).into()
}

/// Turn the function in a `guard.rs` into the check that runs before anything in its folder and
/// the folders below: layouts, pages, `route.rs` handlers, kept pages, and the actions defined
/// there, before their upload or form is read.
///
/// ```ignore
/// // app/account/guard.rs
/// #[guard]
/// async fn guard(user: Option<User>) -> Result<(), Redirect> {
///     if user.is_some() { Ok(()) } else { Err(Redirect::to("/signin")) }
/// }
/// ```
///
/// Arguments are extractors that work on request parts, as for a page. It returns `()` to let the
/// request through, or a `Result<(), E>` where `E` turns into the response to send instead. An
/// `Error` shows on the `error.rs` or `not_found.rs` above the guard's folder. Guards of outer
/// folders run first.
#[proc_macro_attribute]
pub fn guard(args: TokenStream, item: TokenStream) -> TokenStream {
    segment::expand(segment::Kind::Guard, args.into(), item.into()).into()
}

/// Turn a function into a layout that wraps every page below its folder.
///
/// Same as `#[page]`, plus it must take `children: Children` and render `{children}` once.
#[proc_macro_attribute]
pub fn layout(args: TokenStream, item: TokenStream) -> TokenStream {
    segment::expand(segment::Kind::Layout, args.into(), item.into()).into()
}

/// Turn a function into a server action: a `POST` endpoint at `/_cf/action/<hash>`.
///
/// ```ignore
/// #[action]
/// async fn sign(State(db): State<Db>, Form(entry): Form<Entry>) -> Result<Redirect> {
///     let entry = entry.validate()?; // an `Invalid` with field errors
///     db.add(entry).await?;
///     Ok(Redirect::to(Route::Guestbook))
/// }
/// ```
///
/// - Arguments are extractors, as in an Axum handler. A body extractor like `Form<T>` goes last.
/// - It returns anything that turns into a response. After a form post that is usually
///   `Redirect::to(route)`, `Redirect::back()` to the form's page, or an `Invalid`, which shows
///   the form's page again with the errors and old input (read them with `FormState<sign>`).
/// - `sign` becomes a unit struct standing for the endpoint. Post to it with
///   `<ActionForm action={sign}>`, and call the function as written with `sign::call`.
/// - A form whose struct has `#[derive(Validate)]` is checked before the function runs.
/// - `#[action(upload = "50MB")]` lets this action take larger uploads than the app's limit, or
///   smaller ones only.
/// - Every post must carry the page's CSRF token, which `<ActionForm>` adds. A hand-written
///   `<form action={sign}>` has none and is refused with `403`. Scripts send the token in an
///   `x-cf-csrf` header. Endpoints other sites call (webhooks) belong in `route.rs` instead.
/// - Put actions in `page.rs`, `layout.rs` or `actions.rs` anywhere in `app/`. The router mounts
///   each one and re-exports it as `crate::actions::sign`, so names must be unique in the app.
/// - The hash comes from the name only: moving an action to another file keeps its URL.
#[proc_macro_attribute]
pub fn action(args: TokenStream, item: TokenStream) -> TokenStream {
    action::expand(args.into(), item.into()).into()
}

/// State a form's rules on its fields, once: the action checks them before it runs, and
/// `FormState::input` gives them to the browser. See the trait `Validate` for what they are.
#[proc_macro_derive(Validate, attributes(validate))]
pub fn validate(item: TokenStream) -> TokenStream {
    validate::expand(item.into()).into()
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

/// Turn a function into an island: a component the server renders and the browser hydrates.
///
/// ```ignore
/// #[island]
/// pub fn Counter(start: i32) -> View {
///     let count = signal(start);
///     view! {
///         <button on:click={move |_| count.update(|n| *n += 1)}>{count}</button>
///     }
/// }
/// ```
///
/// - Islands live in the app's `islands/` crate, which `coldforge::build()` also compiles to
///   WebAssembly. Pages use them as tags, like components: `<Counter start={3} />`.
/// - Props travel to the browser as JSON, so they must be `Serialize + Deserialize`. Islands
///   take no children and no generics, and their names must be unique in the crate.
/// - On the server the body renders once, and effects do not run. In the browser it runs again
///   to set up signals, then binds to the HTML the server sent without rendering it again.
/// - `#[island(load = "...")]` says when the browser starts it: `"now"` (the default), `"idle"`
///   once the page has loaded and the browser is idle, `"visible"` when it nears the viewport,
///   or `"interaction"` on the first pointer, focus or touch (a click made before it is ready
///   is replayed). The wasm is fetched only when the first island on the page needs it.
#[proc_macro_attribute]
pub fn island(args: TokenStream, item: TokenStream) -> TokenStream {
    island::expand(args.into(), item.into()).into()
}
