use std::time::Duration;

use coldforge::prelude::*;

/// Below the loading.rs folder: renders with the page, after the loading view was sent.
#[layout]
async fn layout(children: Children) -> View {
    tokio::time::sleep(Duration::from_millis(100)).await;
    view! { <div class="deeper">{children}</div> }
}
