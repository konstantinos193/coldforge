use std::time::Duration;

use coldforge::prelude::*;

#[page]
async fn page() -> View {
    tokio::time::sleep(Duration::from_millis(300)).await;
    view! { <p class="report">"The report"</p> }
}

pub fn metadata() -> Metadata {
    Metadata::new().title("Slow report")
}
