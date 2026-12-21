//! npm components in Coldforge pages: `<JsIsland src="package:Export" props={...} />`.
//!
//! Internal to Coldforge: apps depend on the `coldforge` crate, and only that crate's API is
//! covered by its stability promise.
//!
//! Without features this crate only parses what a `src` names ([`spec`]), which `view!` uses to
//! check it at compile time. With `build`, [`build::build`] (called by `coldforge::build()`)
//! finds every `<JsIsland>` in the app's `app/` and `src/` folders, writes a loader that mounts
//! each one when it is due, and bundles it with esbuild from the app's `node_modules`, into
//! content-hashed chunks that the app embeds and serves under `/_cf/js/`. Node and npm are
//! needed at build time only.
//!
//! Components are written for Preact by default, with `react` and `react-dom` aliased to
//! `preact/compat` so most React components and libraries work unchanged; `framework = "react"`
//! under `[js]` in `coldforge.toml` uses React itself.

pub mod spec;

#[cfg(feature = "build")]
pub mod build;
