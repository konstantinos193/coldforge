//! Coldforge: file-based routing, one Rust binary.
//!
//! Pages live in an `app/` folder and the folder is the router. A build script scans it and
//! generates a typed `Route` enum plus an Axum router, which [`app!`] pulls into your crate.
//!
//! ```text
//! my-app/
//!   build.rs              fn main() { coldforge::build() }
//!   src/main.rs           coldforge::app!(); then serve router()
//!   app/
//!     layout.rs           #[layout] wraps every page
//!     page.rs             #[page] for /
//!     rooms/[id]/page.rs  #[page] for /rooms/:id, Route::RoomsId { id }
//! ```
//!
//! Features: `runtime` (default) is everything an app uses at run time. `build` adds
//! `coldforge::build()` for `build.rs`; depend on it there with `default-features = false`.
//! `island` is for the app's `islands/` crate, which also compiles to WebAssembly, and
//! `build-islands` makes `coldforge::build()` compile that crate and embed it.

#[cfg(feature = "build")]
pub use coldforge_router::{RouterError, build, generate};

#[cfg(feature = "runtime")]
pub use {
    axum,
    coldforge_macros::{action, asset, layout, page},
    coldforge_server::{
        Action, ActionForm, ActionFormProps, AppRoute, Children, ClientIp, CspNonce, Error, Form,
        FormState, IntoSegment, Invalid, JsIsland, JsIslandProps, MemoryStore, Multipart,
        PageError, Redirect, Result, ServerConfig, Session, SessionStore, Sessions, StoreFuture,
        cache, multipart, serve,
    },
    coldforge_view::{Await, AwaitProps, Awaitable, Head, HeadProps, Metadata},
};

/// Sessions in Redis, shared by every instance of the app.
#[cfg(feature = "redis")]
pub use coldforge_server::RedisStore;

#[cfg(any(feature = "runtime", feature = "island"))]
pub use {
    coldforge_macros::{component, view},
    coldforge_view::{AttributeValue, Attributes, Html, HtmlWriter, Render, SpreadAttributes},
};

/// What `view!` returns: rendered HTML on the server.
#[cfg(all(
    any(feature = "runtime", feature = "island"),
    not(target_arch = "wasm32")
))]
pub use coldforge_view::View;

/// What `view!` returns: in WebAssembly, the code that hydrates the HTML the server rendered.
#[cfg(all(feature = "island", target_arch = "wasm32"))]
pub use coldforge_island::View;

#[cfg(feature = "island")]
pub use {
    coldforge_island::{
        CallError, Done, Each, Event, FieldErrors, Memo, ServerAction, Signal, each, each_item,
        effect, form_value, memo, on_cleanup, on_js_event, signal, spawn, untrack,
    },
    coldforge_macros::island,
};

/// Everything a page, layout, action, component or island usually needs.
#[cfg(any(feature = "runtime", feature = "island"))]
pub mod prelude {
    pub use crate::{AttributeValue, Attributes, Html, Render, View, component, view};
    #[cfg(feature = "island")]
    pub use crate::{
        CallError, Event, Memo, ServerAction, Signal, each, each_item, effect, form_value, island,
        memo, on_cleanup, on_js_event, signal, spawn, untrack,
    };
    #[cfg(feature = "runtime")]
    pub use {
        crate::{
            Action, ActionForm, ActionFormProps, Await, AwaitProps, Children, ClientIp, CspNonce,
            Error, Form, FormState, Head, HeadProps, Invalid, JsIsland, JsIslandProps, Metadata,
            Multipart, PageError, Redirect, Result, Session, action, cache::cached,
            cache::revalidate_tag, cache::try_cached, layout, page,
        },
        axum::extract::{Path, Query, State},
        axum::http::StatusCode,
    };
}

/// Pull the routes generated from `app/` into this module: a `Route` enum, `router()`, and an
/// `actions` module re-exporting every `#[action]` when there are any.
///
/// Call it once, in `main.rs` or `lib.rs`, in a crate whose `build.rs` calls
/// `coldforge::build()`. Pass the app state type if pages extract `State`:
///
/// ```ignore
/// coldforge::app!();                     // router() -> axum::Router<()>
/// coldforge::app!(state = crate::AppState);   // router() -> axum::Router<AppState>
/// ```
#[cfg(feature = "runtime")]
#[macro_export]
macro_rules! app {
    () => {
        $crate::app!(state = ());
    };
    (state = $state:ty) => {
        #[doc(hidden)]
        pub type __CfAppState = $state;
        include!(concat!(env!("OUT_DIR"), "/coldforge_routes.rs"));
    };
}

/// HTTPS with post-quantum key exchange: the provider and config `serve()` uses.
#[cfg(feature = "tls")]
pub use coldforge_server::tls;

#[doc(hidden)]
#[cfg(any(feature = "runtime", feature = "island"))]
pub mod __private {
    #[cfg(feature = "runtime")]
    pub use {
        axum,
        coldforge_server::path,
        coldforge_server::{
            Action, ActionInput, AppRoute, Fallbacks, FormContext, IntoMetadata, IntoSegment,
            IslandsScript, JsIslandsScript, Mounted, PageCache, PageCacheLayer, PageError,
            ParamsFn, ParamsFuture, Rendering, StaticAsset, Stylesheets, UrlPattern, answer_params,
            assert_mounted, extract_metadata, fallback_response, finish_loading_page, finish_page,
            http_layers, limit_handler, prerender_on_start, respond, respond_with_metadata,
            run_action, same_name, static_params, static_response, tower, trace_routes,
        },
        tokio,
    };

    pub use coldforge_view as view;

    #[cfg(feature = "island")]
    pub use coldforge_island as island;

    /// Without the `island` feature `on:` handlers have nothing to attach to: say so.
    #[cfg(not(feature = "island"))]
    pub mod island {
        /// Implemented by nothing.
        #[diagnostic::on_unimplemented(
            message = "`on:` event handlers only work inside an `#[island]`",
            label = "this handler would never run",
            note = "pages render on the server only; put interactive parts in the app's                     `islands/` crate and mark them `#[island]`"
        )]
        pub trait OnlyInIslands {}

        /// Rejects every handler.
        pub fn event<F: OnlyInIslands>(handler: F) -> F {
            handler
        }
    }
}
