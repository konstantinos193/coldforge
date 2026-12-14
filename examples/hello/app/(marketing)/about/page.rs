use coldforge::prelude::*;

/// Static: rendered once when the server starts, then served from memory.
#[page(static)]
fn page() -> View {
    view! {
        <h1>"About"</h1>
        <p>"This page lives in app/(marketing)/about/: the group folder adds no URL segment."</p>
    }
}
