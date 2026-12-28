use coldforge::prelude::*;

#[page]
fn page(error: PageError) -> View {
    view! { <p class="refused">"Staff: " {error.status().as_u16()} " " {error.message().to_owned()}</p> }
}
