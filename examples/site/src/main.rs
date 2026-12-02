//! Serves the website.

#[tokio::main]
async fn main() -> std::io::Result<()> {
    coldforge::serve(site::router()).await
}
