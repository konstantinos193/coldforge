use coldforge::prelude::*;

mod arguments {
    use super::*;

    #[guard("/account")]
    fn guard() {}
}

mod generic {
    use super::*;

    #[guard]
    fn guard<T>() {}
}

mod output {
    use super::*;

    #[guard]
    fn guard() -> bool {
        true
    }
}

fn main() {}
