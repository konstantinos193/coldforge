use coldforge::prelude::*;

use crate::{AppState, Route};

/// Kept for a minute and served from memory: the page renders again after that, or as soon as a
/// booking request revalidates the `rooms` tag.
#[page(cache(revalidate = "60s", tags = ["rooms"]))]
async fn page(State(state): State<AppState>) -> View {
    view! {
        <ul>
            {state.rooms.iter().map(|room| {
                let asked = state.requests_for(room.id).len();
                view! {
                    <li>
                        <a href={Route::RoomsId { id: room.id }}>{&room.name}</a>
                        {(asked > 0).then(|| view! { " " <small>{asked} " asked"</small> })}
                    </li>
                }
            }).collect::<Vec<_>>()}
        </ul>
    }
}
