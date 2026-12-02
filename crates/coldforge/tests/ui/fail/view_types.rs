use coldforge::prelude::*;

struct NotRenderable;

fn main() {
    let value = NotRenderable;
    let _ = view! { <p>{value}</p> };
    let _ = view! { <p class={value} /> };
}
