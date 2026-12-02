use std::collections::HashMap;

use coldforge::prelude::*;

#[page]
async fn page(Query(query): Query<HashMap<String, String>>) -> View {
    let term = query.get("q").cloned().unwrap_or_default();
    view! { <input name="q" value={term} disabled={query.contains_key("lock")} /> }
}
