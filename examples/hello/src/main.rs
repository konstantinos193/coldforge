//! Serves the hello example.

#[tokio::main]
async fn main() -> std::io::Result<()> {
    coldforge::serve(hello::router().with_state(hello::AppState::demo())).await
}
