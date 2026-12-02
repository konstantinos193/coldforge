use coldforge::prelude::*;

#[component]
fn Unit(value: ()) -> View {
    view! { {value} }
}

fn main() {
    let _ = view! { <Unit /> };
}
