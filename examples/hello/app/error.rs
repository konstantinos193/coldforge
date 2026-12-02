//! Shown, inside the root layout, when a page or layout fails with any status other than 404,
//! like `/rooms/abc`, whose id is not a number. A 5xx never shows its cause.

use coldforge::prelude::*;

#[page]
async fn page(error: PageError) -> View {
    view! {
        <h1>"Something went wrong"</h1>
        <p class="error">{error.status().as_u16()} " " {error.message()}</p>
    }
}
