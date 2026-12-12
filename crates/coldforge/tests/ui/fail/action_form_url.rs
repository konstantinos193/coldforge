use coldforge::prelude::*;

fn main() {
    let url = "/rooms";
    let _ = view! { <ActionForm action="/rooms">"Send"</ActionForm> };
    let _ = view! { <ActionForm action={url}>"Send"</ActionForm> };
}
