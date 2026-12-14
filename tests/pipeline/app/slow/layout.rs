use coldforge::prelude::*;

/// Sent at once for every page below: the loading view goes in its slot.
#[layout]
fn layout(children: Children) -> View {
    view! { <head><Head /></head><section class="slow">{children}</section> }
}
