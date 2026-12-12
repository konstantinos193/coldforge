use coldforge::prelude::*;

#[action]
fn save() -> bool {
    true
}

#[action]
async fn submit() -> bool {
    true
}

// Not an app: pretend the router mounted these.
impl coldforge::__private::Mounted for save {}
impl coldforge::__private::Mounted for submit {}

fn main() {}
