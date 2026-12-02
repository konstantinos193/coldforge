use coldforge::prelude::*;

mod generic_page {
    use super::*;

    #[page]
    fn index<T>() {}
}

mod generic_layout {
    use super::*;

    #[layout]
    fn shell<T>(children: Children) {}
}

mod missing_children {
    use super::*;

    #[layout]
    fn shell() {}
}

struct Handler;

impl Handler {
    #[page]
    fn index(&self) {}

    #[layout]
    fn shell(&self, children: Children) {}
}

fn main() {}
