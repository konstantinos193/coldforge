use coldforge::prelude::*;
use hello_islands::{Counter, CounterProps};

use crate::Route;

/// Two independent forms on one page, with its own stylesheet. The counter island puts the
/// islands script on the page, so both forms post with `fetch`.
#[page]
async fn page(session: Session) -> View {
    let notice = session.take_flash("notice");
    view! {
        <h1>"Notes"</h1>
        {notice.map(|notice| view! { <p class="notice">{notice}</p> })}
        <Counter start={0} />
        <ActionForm action={subscribe}>
            <label>"Email " <input name="email" /></label>
            <button class="subscribe">"Subscribe"</button>
        </ActionForm>
        <ActionForm action={add_note}>
            <label>"Note " <input name="note" /></label>
            <button class="add-note">"Add note"</button>
        </ActionForm>
    }
}

pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Notes")
        .description("Notes and the newsletter")
        .stylesheet(coldforge::asset!("/notes.css"))
}

#[derive(serde::Deserialize)]
struct Subscription {
    email: String,
}

/// Signs up for the newsletter, then shows the notes again with a notice.
#[action]
async fn subscribe(session: Session, Form(form): Form<Subscription>) -> Redirect {
    session.flash("notice", format!("Subscribed {}.", form.email.trim()));
    Redirect::back()
}

#[derive(serde::Deserialize)]
struct NewNote {
    note: String,
}

/// Adds a note, then goes to the page that confirms it.
#[action]
async fn add_note(session: Session, Form(form): Form<NewNote>) -> Redirect {
    session.flash("notice", format!("Added: {}", form.note.trim()));
    Redirect::to(Route::NotesDone)
}
