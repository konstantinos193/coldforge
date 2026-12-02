use coldforge::prelude::*;

use crate::{AppState, Entry, Route};

/// Adds a name to the guestbook, then goes back to it.
#[action]
pub async fn sign(State(state): State<AppState>, Form(entry): Form<Entry>) -> Result<Redirect> {
    let name = entry.name.trim();
    let mut invalid = Invalid::new();
    if name.is_empty() {
        invalid.add("name", "Write your name");
    }
    if name.chars().count() > 40 {
        invalid.add("name", "Use at most 40 characters");
    }
    if state.entries().iter().any(|signed| signed == name) {
        invalid.add_message("That name is already in the guestbook");
    }
    invalid.check()?;
    state.edit_guestbook(|entries| entries.push(name.to_owned()));
    Ok(Redirect::to(Route::Guestbook))
}

/// Counts a wave, then shows the page it came from again.
#[action]
pub async fn wave(State(state): State<AppState>) -> Redirect {
    state.wave();
    Redirect::back()
}
