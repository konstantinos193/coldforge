use std::time::Duration;

use coldforge::prelude::*;

#[page]
async fn page() -> Result<View> {
    tokio::time::sleep(Duration::from_millis(300)).await;
    Err(Error::internal("the database password is hunter2"))
}
