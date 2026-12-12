use std::collections::HashMap;

use coldforge::prelude::*;

/// Echoes `q` into text, an attribute, a URL attribute and a data attribute.
/// Dynamic content inside `<script>` or `<style>` does not compile: see
/// `crates/coldforge/tests/ui/fail/script_dynamic.rs`.
#[page]
fn page(Query(query): Query<HashMap<String, String>>) -> View {
    let q = query.get("q").cloned().unwrap_or_default();
    view! {
        <p class="text">{q.clone()}</p>
        <input name="q" value={q.clone()} />
        <a href={q.clone()}>"link"</a>
        <div data-q={q}></div>
    }
}
