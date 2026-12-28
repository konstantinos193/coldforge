use coldforge::prelude::*;

/// Kept for everyone the guard lets in, and for nobody else.
#[page(cache(revalidate = 60))]
fn page() -> View {
    view! { <p class="secret">"Kept secret"</p> }
}
