//! Shown, inside the root layout, for any URL that matches no page, and when a page returns
//! `Error::not_found()` with no closer `not_found.rs`.

use coldforge::prelude::*;

use crate::Route;

pub fn metadata() -> Metadata {
    Metadata::new().title("Not found")
}

#[page]
async fn page() -> View {
    view! {
        <h1>"Page not found"</h1>
        <p>"Nothing lives at this address. " <a href={Route::Home}>"Go home"</a></p>
    }
}
