use coldforge::prelude::*;

/// Behind `app/middleware.rs`.
#[page]
fn page() -> View {
    view! { <p>{crate::ADMIN_SECRET}</p> }
}
