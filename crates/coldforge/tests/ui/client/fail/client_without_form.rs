use coldforge::prelude::*;
use coldforge_island::ServerAction;

pub const CANCEL: ServerAction<()> = ServerAction::new("cancel");

// Nothing reads a form, so there is nothing for the island to send.
#[action(client = CANCEL)]
async fn cancel() -> &'static str {
    "cancelled"
}

fn main() {}
