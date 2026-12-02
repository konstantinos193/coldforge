use coldforge::prelude::*;

use crate::AppState;
use crate::actions::sign;

#[page]
async fn page(State(state): State<AppState>) -> View {
    view! {
        <form method="post" action={sign}>
            <input name="name" />
            <button>"Sign"</button>
        </form>
        <ul>
            {state.entries().into_iter().map(|name| view! { <li>{name}</li> }).collect::<Vec<_>>()}
        </ul>
    }
}

/// An action next to the page it belongs to, with no body to read.
#[action]
async fn clear(State(state): State<AppState>) -> StatusCode {
    state.edit_guestbook(Vec::clear);
    StatusCode::NO_CONTENT
}
