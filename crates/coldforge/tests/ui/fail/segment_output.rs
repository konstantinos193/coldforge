use coldforge::prelude::*;

#[page]
fn index() -> u32 {
    42
}

mod shell {
    use super::*;

    #[layout]
    async fn shell(_children: Children) -> u32 {
        42
    }
}

fn main() {}
