use coldforge::prelude::*;
use hello_islands::{Counter, CounterProps};

#[page]
async fn page() -> View {
    view! {
        <h1>"An island"</h1>
        <p>"The server rendered this counter. In the browser it hydrates: the buttons work without the page rendering it again."</p>
        <Counter start={3} />
        <p>"Everything outside the island stays plain HTML."</p>
    }
}

pub fn metadata() -> Metadata {
    Metadata::new().title("Counter")
}
