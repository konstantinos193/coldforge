use coldforge::prelude::*;

#[component]
fn card() {}

#[component]
async fn AsyncCard() {}

#[component]
fn TupleProp((title,): (String,)) {}

struct Handler;

impl Handler {
    #[component]
    fn Card(&self) {}
}

fn main() {}
