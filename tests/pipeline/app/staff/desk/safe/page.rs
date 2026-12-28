use coldforge::prelude::*;

use crate::AppState;

#[page]
fn page() -> View {
    view! { <p class="secret">"The safe"</p> }
}

#[action]
async fn open(State(state): State<AppState>) -> StatusCode {
    state.wave();
    StatusCode::NO_CONTENT
}
