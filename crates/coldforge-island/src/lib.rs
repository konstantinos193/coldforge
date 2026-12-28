//! Islands runtime for Coldforge: signals, server rendering of islands, and hydration.
//!
//! Internal to Coldforge: apps depend on the `coldforge` crate, and only that crate's API is
//! covered by its stability promise.
//!
//! An island is a component marked `#[island]`, living in the app's `islands/` crate. That
//! crate compiles twice: into the server, where an island renders to HTML like any component,
//! and to WebAssembly, where the same function *hydrates* that HTML: it walks the DOM the
//! server sent, attaches event listeners, and keeps the dynamic parts in step with its
//! signals. Nothing is rendered twice.
//!
//! ```ignore
//! use coldforge::prelude::*;
//!
//! #[island]
//! pub fn Counter(start: i32) -> View {
//!     let count = signal(start);
//!     view! {
//!         <button on:click={move |_| count.update(|n| *n -= 1)}>"-"</button>
//!         <output>{count}</output>
//!         <button on:click={move |_| count.update(|n| *n += 1)}>"+"</button>
//!     }
//! }
//! ```
//!
//! - [`signal`] holds a value; [`memo`] derives one; [`effect`] runs code when they change.
//! - In `view!`, `{signal}`, `{memo}` and `{move || ...}` are reactive text, and the same work as
//!   attribute values. Anything else renders once, on the server.
//! - A `{move || ...}` that returns a view (or an `Option` or `Vec` of views) shows, hides and
//!   swaps markup; [`each`] keeps a keyed list in step with a signal, and [`each_item`] also
//!   keeps each kept row's item up to date.
//! - `on:click={handler}` attaches a listener; the handler takes a [`web_sys::Event`].
//! - Props are serialized into the page as JSON, so they must be `Serialize + Deserialize`.
//! - [`ServerAction`] calls a server `#[action]` from an event handler, with [`spawn`].

#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use serde_json;
#[doc(hidden)]
pub use {js_sys, serde, wasm_bindgen, web_sys};

mod form;
// The browser reads props and replies with it; the server only in tests, against `serde_json`.
#[cfg(any(target_arch = "wasm32", test))]
mod json;

mod reactive;
#[doc(hidden)]
pub use reactive::live_nodes;
pub use reactive::{Memo, Scope, Signal, effect, memo, on_cleanup, scope, signal, untrack};

/// The browser event passed to `on:` handlers.
pub use web_sys::Event;

mod render;

mod each;
pub use each::{ByItem, ByValue, Each, ItemView, each, each_item};

mod js_event;
mod server_event;
pub use js_event::on_js_event;
pub use server_event::on_server_event;

mod action;
pub use action::{CallError, Done, FieldErrors, ServerAction, form_value, spawn};

#[cfg(not(target_arch = "wasm32"))]
mod server;
#[cfg(not(target_arch = "wasm32"))]
pub use server::render_island;

#[cfg(target_arch = "wasm32")]
pub mod dom;
#[cfg(target_arch = "wasm32")]
pub use dom::View;

/// Type-check an `on:` handler. `view!` calls this, on the server too, so a handler that does
/// not compile fails the server build rather than only the browser one.
#[doc(hidden)]
pub fn event<F: FnMut(Event) + 'static>(handler: F) -> F {
    handler
}

/// When the browser starts an island, from `#[island(load = "...")]`.
///
/// The islands script fetches the wasm only once the first island on the page needs it, so a
/// page whose islands all wait downloads nothing until one is due.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    /// As soon as the page loads (the default).
    Now,
    /// When the browser is idle after loading the page (`requestIdleCallback`).
    Idle,
    /// When the island comes within 200 pixels of the viewport.
    Visible,
    /// On the first pointer, focus or touch on the island; a click made before it is ready is
    /// replayed once it is.
    Interaction,
}

impl Load {
    /// The `data-load` value the islands script reads, `None` for [`Load::Now`].
    pub fn attribute(self) -> Option<&'static str> {
        match self {
            Self::Now => None,
            Self::Idle => Some("idle"),
            Self::Visible => Some("visible"),
            Self::Interaction => Some("interaction"),
        }
    }
}

/// Mark a closure in `view!` as reactive: in the browser it reruns when what it reads changes.
#[doc(hidden)]
pub struct Reactive<F>(pub F);

/// Wrap a closure written in `view!` (`{move || ...}`) so hydration binds it.
#[doc(hidden)]
pub fn reactive<F: Fn() -> T + 'static, T>(f: F) -> Reactive<F> {
    Reactive(f)
}
