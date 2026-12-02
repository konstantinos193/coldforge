use coldforge::prelude::*;

use crate::AppState;

#[layout]
async fn layout(children: Children, State(state): State<AppState>) -> View {
    state.barrier.wait().await;
    view! { <section>{children}</section> }
}
