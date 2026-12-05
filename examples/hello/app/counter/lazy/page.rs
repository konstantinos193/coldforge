use coldforge::prelude::*;
use hello_islands::{ClickCounter, ClickCounterProps, VisibleCounter, VisibleCounterProps};

#[page]
async fn page() -> View {
    view! {
        <h1>"Islands that wait"</h1>
        <p>"Nothing here runs until it is needed: the page downloads no WebAssembly until you touch the first counter or scroll to the second."</p>
        <section id="interaction">
            <h2>"On interaction"</h2>
            <ClickCounter start={0} />
        </section>
        <div style="height:200vh"></div>
        <section id="visible">
            <h2>"When visible"</h2>
            <VisibleCounter start={10} />
        </section>
    }
}

pub fn metadata() -> Metadata {
    Metadata::new().title("Lazy islands")
}
