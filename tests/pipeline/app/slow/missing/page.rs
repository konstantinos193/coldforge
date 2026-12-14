use std::time::Duration;

use coldforge::prelude::*;

#[page]
async fn page(Query(query): Query<std::collections::HashMap<String, String>>) -> Result<View> {
    if !query.contains_key("now") {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Err(Error::not_found())
}
