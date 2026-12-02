use coldforge::prelude::*;

#[action]
fn save<T>() {}

struct Handler;

impl Handler {
    #[action]
    fn submit(&self) {}
}

fn main() {}
