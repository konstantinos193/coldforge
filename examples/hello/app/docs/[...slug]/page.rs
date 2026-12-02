use coldforge::prelude::*;

#[page]
async fn page(Path(slug): Path<String>) -> View {
    view! {
        <h1>"Docs"</h1>
        <p>"You asked for " <code>{slug}</code> "."</p>
    }
}
