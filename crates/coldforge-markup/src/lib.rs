//! The markup compiler behind `view!`, in a crate of its own so `coldforge dev` runs the same
//! code as the macro.
//!
//! Internal to Coldforge: apps depend on the `coldforge` crate, and only that crate's API is
//! covered by its stability promise.
//!
//! [`expand`] is `view!`. [`hot::parse`] finds every `view!` in a Rust file and gives the
//! static HTML of each, as the macro writes it, with a fingerprint of the Rust code between:
//! when an edit changes only the HTML, `coldforge dev` hands the new pieces to the running app
//! instead of recompiling (see [`hot`]).

mod view;

pub mod hot;

pub use view::expand;
