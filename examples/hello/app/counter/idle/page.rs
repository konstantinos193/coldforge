use coldforge::prelude::*;
use hello_islands::{IdleCounter, IdleCounterProps};

#[page]
async fn page() -> View {
    view! {
        <h1>"An island that starts when the browser is idle"</h1>
        <p>"The page loads first; the counter starts once the browser has nothing more urgent to do, without waiting for you."</p>
        <section id="idle">
            <IdleCounter start={5} />
        </section>
    }
}

pub fn metadata() -> Metadata {
    Metadata::new().title("Idle island")
}
