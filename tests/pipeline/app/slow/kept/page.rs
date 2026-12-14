use std::time::Duration;

use coldforge::prelude::*;

#[page(static)]
async fn page() -> View {
    tokio::time::sleep(Duration::from_millis(300)).await;
    view! { <p class="kept">"Kept whole"</p> }
}
