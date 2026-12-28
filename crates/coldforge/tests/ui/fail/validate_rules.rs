use coldforge::prelude::*;

#[derive(Validate)]
struct UnknownRule {
    #[validate(requird)]
    name: String,
}

#[derive(Validate)]
struct EmptyLength {
    #[validate(length())]
    name: String,
}

#[derive(Validate)]
struct NothingPasses {
    #[validate(range(min = 10, max = 2))]
    nights: u8,
}

#[derive(Validate)]
struct HalfACharacter {
    #[validate(length(max = 2.5))]
    name: String,
}

#[derive(Validate)]
struct BadPattern {
    #[validate(pattern = "[a-z")]
    code: String,
}

#[derive(Validate)]
struct MessageAlone {
    #[validate(message = "Tell us your name")]
    name: String,
}

#[derive(Validate)]
struct NoNames(String);

#[derive(Validate)]
enum NotAStruct {
    One,
}

fn main() {}
