use coldforge::prelude::*;

#[page]
fn page(error: PageError) -> View {
    view! { <p class="missing">"No such report (" {error.status().as_u16()} ")"</p> }
}
