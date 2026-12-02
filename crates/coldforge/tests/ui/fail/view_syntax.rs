use coldforge::prelude::*;

fn main() {
    let _ = view! { <p>unquoted text</p> };
    let _ = view! { <{tag} /> };
    let _ = view! { <div {..42} /> };
    let _ = view! { <div<T> /> };
}
