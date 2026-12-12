use coldforge::prelude::*;

use crate::Note;

/// Refuses an empty note, else goes back to the form's page.
#[action]
pub async fn note(Form(input): Form<Note>) -> Result<Redirect> {
    let mut invalid = Invalid::new();
    if input.text.trim().is_empty() {
        invalid.add("text", "Write something");
    }
    invalid.check()?;
    Ok(Redirect::back())
}
