use coldforge::prelude::*;

/// Shown where the report goes while it is being added up.
#[page]
fn loading() -> View {
    view! { <p class="loading">"Adding up the month..."</p> }
}
