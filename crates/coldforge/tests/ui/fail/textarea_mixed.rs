use coldforge::prelude::*;

fn main() {
    let name = "Ada";
    let _ = view! { <textarea>"Dear " {name}</textarea> };
}
