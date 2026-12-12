use std::collections::HashMap;

use coldforge::prelude::*;

/// Echoes `q` into text, an attribute, a URL attribute, a script and a style element.
#[page]
fn page(Query(query): Query<HashMap<String, String>>) -> View {
    let q = query.get("q").cloned().unwrap_or_default();
    view! {
        <p class="text">{q.clone()}</p>
        <input name="q" value={q.clone()} />
        <a href={q.clone()}>"link"</a>
        <script>{q.clone()}</script>
        <style>{q}</style>
    }
}
