use coldforge::prelude::*;

/// Static, at the URLs `guides` lists: rendered when the server starts, and written as files by
/// `coldforge build --prerender`. Other URLs render on their first visit, then are kept too.
#[page(static(tags = ["docs"], params = guides))]
async fn page(Path(slug): Path<String>) -> View {
    view! {
        <h1>"Docs"</h1>
        <p>"You asked for " <code>{slug}</code> "."</p>
    }
}

async fn guides() -> Vec<crate::Route> {
    ["getting-started", "deploying"]
        .map(|guide| crate::Route::DocsSlug {
            slug: vec!["guide".to_owned(), guide.to_owned()],
        })
        .into()
}
