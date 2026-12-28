use coldforge::prelude::*;

use crate::AppState;

/// Takes a big file, which nobody the guard refuses can make it read.
#[action(upload = "20MB")]
pub async fn scan(State(state): State<AppState>, mut form: Multipart) -> Result<Redirect> {
    while let Some(field) = form.next_field().await? {
        field.bytes().await?;
    }
    state.wave();
    Ok(Redirect::back())
}
