use coldforge::prelude::*;
use coldforge::{Form, Session};

#[derive(serde::Deserialize)]
struct Entry {
    name: String,
}

#[action]
async fn sign(Form(entry): Form<Entry>, session: Session) -> coldforge::Redirect {
    let _ = (entry.name, session);
    coldforge::Redirect::to("/")
}

#[page]
async fn page(Form(entry): Form<Entry>) -> View {
    view! { <p>{entry.name}</p> }
}

fn main() {}
