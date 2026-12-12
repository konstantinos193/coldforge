//! Serves the fixture, for `tests/wire.rs`.

#[tokio::main]
async fn main() -> std::io::Result<()> {
    coldforge::serve(
        coldforge_security_tests::router().with_state(coldforge_security_tests::AppState),
    )
    .await
}
