use coldforge::prelude::*;

use crate::AppState;

#[page]
async fn page(State(state): State<AppState>) -> View {
    state.barrier.wait().await;
    view! { <p>"both ran"</p> }
}
