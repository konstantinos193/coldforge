use coldforge::axum::response::Redirect;
use coldforge::prelude::*;

use crate::{AppState, Entry};

/// Adds a name to the guestbook, then goes back to it.
#[action]
pub async fn sign(State(state): State<AppState>, Form(entry): Form<Entry>) -> Redirect {
    state.edit_guestbook(|entries| entries.push(entry.name));
    Redirect::to("/guestbook")
}
