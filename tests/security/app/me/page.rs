use coldforge::prelude::*;

/// Per-visitor content from the session: must never be stored by a shared cache.
#[page]
fn page(session: Session) -> View {
    let name: Option<String> = session.get("name");
    view! { <p>{name.unwrap_or_default()}</p> }
}
