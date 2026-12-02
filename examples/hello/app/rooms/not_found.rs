//! Shown inside the rooms layout for `/rooms/999` and any other unknown URL under `/rooms`.

use coldforge::prelude::*;

use crate::Route;

#[page]
async fn page() -> View {
    view! {
        <p class="missing">"There is no such room. " <a href={Route::Rooms}>"See them all"</a></p>
    }
}
