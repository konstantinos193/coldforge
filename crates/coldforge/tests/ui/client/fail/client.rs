use coldforge::prelude::*;
use coldforge_island::ServerAction;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Booking {
    pub name: String,
}

#[derive(Serialize, Deserialize)]
pub struct Other {
    pub name: String,
}

pub const BOOK: ServerAction<Booking> = ServerAction::new("book");

// The stub names another action.
#[action(client = BOOK)]
async fn reserve(Form(booking): Form<Booking>) -> &'static str {
    if booking.name.is_empty() { "empty" } else { "ok" }
}

// The stub sends another type.
#[action(client = BOOK)]
async fn book(Form(other): Form<Other>) -> &'static str {
    if other.name.is_empty() { "empty" } else { "ok" }
}

// The last argument is not a form.
#[action(client = BOOK)]
async fn rename(State(name): State<String>) -> &'static str {
    if name.is_empty() { "empty" } else { "ok" }
}

fn main() {}
