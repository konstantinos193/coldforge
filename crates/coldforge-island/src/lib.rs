//! Islands runtime for Coldforge: signals, server rendering of islands, and hydration.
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
//! - `on:click={handler}` attaches a listener; the handler takes a [`web_sys::Event`].
//! - Props are serialized into the page as JSON, so they must be `Serialize + Deserialize`.

#[doc(hidden)]
pub use {js_sys, serde, serde_json, wasm_bindgen, web_sys};

mod reactive;
#[doc(hidden)]
pub use reactive::live_nodes;
pub use reactive::{Memo, Scope, Signal, effect, memo, scope, signal, untrack};

/// The browser event passed to `on:` handlers.
pub use web_sys::Event;

mod render;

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

/// Mark a closure in `view!` as reactive: in the browser it reruns when what it reads changes.
#[doc(hidden)]
pub struct Reactive<F>(pub F);

/// Wrap a closure written in `view!` (`{move || ...}`) so hydration binds it.
#[doc(hidden)]
pub fn reactive<F: Fn() -> T + 'static, T>(f: F) -> Reactive<F> {
    Reactive(f)
}
