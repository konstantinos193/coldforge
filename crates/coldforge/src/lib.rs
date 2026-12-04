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

#[cfg(feature = "build")]
pub use coldforge_router::{RouterError, build, generate};

#[cfg(feature = "runtime")]
pub use {
    axum,
    coldforge_macros::{action, component, layout, page, view},
    coldforge_server::{
        Action, ActionForm, ActionFormProps, AppRoute, Children, ClientIp, CspNonce, Error, Form,
        FormState, IntoSegment, Invalid, Multipart, PageError, Redirect, Result, ServerConfig,
        Session, multipart, serve,
    },
    coldforge_view::{
        AttributeValue, Attributes, Head, HeadProps, Html, HtmlWriter, Metadata, Render,
        SpreadAttributes, View,
    },
};

/// Everything a page, layout, action or component usually needs.
#[cfg(feature = "runtime")]
pub mod prelude {
    pub use crate::{
        Action, ActionForm, ActionFormProps, AttributeValue, Attributes, Children, ClientIp,
        CspNonce, Error, Form, FormState, Head, HeadProps, Html, Invalid, Metadata, Multipart,
        PageError, Redirect, Render, Result, Session, View, action, component, layout, page, view,
    };
    pub use axum::extract::{Path, Query, State};
    pub use axum::http::StatusCode;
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
#[cfg(feature = "runtime")]
pub mod __private {
    pub use axum;
    pub use coldforge_server::path;
    pub use coldforge_server::{
        Action, AppRoute, Fallbacks, FormContext, IntoMetadata, IntoSegment, PageError,
        StaticAsset, Stylesheets, UrlPattern, extract_metadata, fallback_response, finish_page,
        http_layers, respond, respond_with_metadata, run_action, static_response, tower,
        trace_routes,
    };
    pub use coldforge_view as view;
    pub use tokio;
}
