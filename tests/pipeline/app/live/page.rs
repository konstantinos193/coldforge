use coldforge::prelude::*;

use crate::{AppState, Route};

#[page]
fn page(State(state): State<AppState>, session: Session) -> View {
    let notice = session.take_flash("notice");
    view! {
        {notice.map(|notice| view! { <p class="notice">{notice}</p> })}
        <ActionForm action={add}>
            <button>"Add"</button>
        </ActionForm>
        <Live tags=["live-page", "live-other"] class="list" id="names">
            <ul>
                {state.entries().into_iter().map(|name| view! { <li>{name}</li> }).collect::<Vec<_>>()}
            </ul>
        </Live>
    }
}

/// Knows nothing of who is looking: it only revalidates its tag.
#[action]
async fn add(State(state): State<AppState>, session: Session) -> Redirect {
    state.edit_guestbook(|entries| entries.push("Ada <b>".to_owned()));
    revalidate_tag("live-page");
    session.flash("notice", "Added.");
    Redirect::to(Route::Live)
}
