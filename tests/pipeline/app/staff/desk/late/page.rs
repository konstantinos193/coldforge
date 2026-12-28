use coldforge::prelude::*;

#[page]
async fn page() -> View {
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    view! { <p class="secret">"Late secret"</p> }
}
