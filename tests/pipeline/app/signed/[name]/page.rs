use coldforge::prelude::*;

use crate::AppState;

/// One page per name in the guestbook, listed from the state the pages read too.
#[page(static(params = names))]
async fn page(Path(name): Path<String>) -> View {
    view! { <p>"Signed by " {name}</p> }
}

async fn names(State(state): State<AppState>) -> Result<Vec<crate::Route>> {
    let names = state.entries();
    if names.is_empty() {
        return Err(Error::internal("nobody signed the guestbook"));
    }
    Ok(names
        .into_iter()
        .map(|name| crate::Route::SignedName { name })
        .collect())
}
