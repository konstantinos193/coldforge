use std::time::Duration;

use coldforge::prelude::*;

#[page]
async fn page() -> View {
    tokio::time::sleep(Duration::from_millis(300)).await;
    view! { <p class="report">"Deep report"</p> }
}
