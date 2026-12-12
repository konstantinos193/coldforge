use coldforge::prelude::*;

#[layout]
fn layout(children: Children) -> View {
    view! { <body>{children}</body> }
}
