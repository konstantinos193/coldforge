use coldforge::prelude::*;

use crate::AppState;

#[page]
fn page() -> View {
    view! {
        <p class="secret">"Keys are in the drawer"</p>
        <ActionForm action={hand_over}><button>"Hand over"</button></ActionForm>
    }
}

/// Guarded by its folder, although it answers at a URL of its own.
#[action]
async fn hand_over(State(state): State<AppState>) -> Redirect {
    state.wave();
    Redirect::back()
}
