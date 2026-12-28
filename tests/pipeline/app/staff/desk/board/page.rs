use coldforge::prelude::*;

#[page]
fn page() -> View {
    view! { <Live tags=["live-board"]><p>"board secret"</p></Live> }
}
