use coldforge::prelude::*;
use coldforge_island::ServerAction;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Booking {
    pub name: String,
}

pub const BOOK: ServerAction<Booking> = ServerAction::new("book");

#[action(client = BOOK)]
async fn book(Form(booking): Form<Booking>) -> Result<Redirect> {
    let _ = booking.name;
    Ok(Redirect::back())
}

// Not an app: pretend the router mounted these.
impl coldforge::__private::Mounted for book {}

fn main() {
    assert_eq!(BOOK.path(), <book as Action>::PATH);
}
