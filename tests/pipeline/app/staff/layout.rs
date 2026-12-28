use coldforge::prelude::*;

/// Above the guard of `desk/`, so what the guard refuses shows inside it.
#[layout]
fn layout(children: Children) -> View {
    view! { <section class="staff">{children}</section> }
}
