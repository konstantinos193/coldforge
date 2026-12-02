use coldforge::prelude::*;

use crate::AppState;
use crate::actions::{sign, wave};

#[page]
async fn page(State(state): State<AppState>, form: FormState<sign>) -> View {
    view! {
        <ActionForm action={sign}>
            {form.message().map(|message| view! { <p class="message">{message}</p> })}
            <input name="name" value={form.old("name")} />
            {form.error("name").map(|error| view! { <p class="error">{error}</p> })}
            <button>"Sign"</button>
        </ActionForm>
        <ActionForm action={wave}>
            <button>"Wave"</button>
        </ActionForm>
        <p class="waves">{state.waves()}</p>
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
