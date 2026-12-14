use coldforge::prelude::*;

/// `/self`: its `Route` variant cannot be `Self`, a Rust keyword, so it is `SelfPage`.
#[page]
fn page() -> View {
    view! { <a href={crate::Route::SelfPage}>"me"</a> }
}
