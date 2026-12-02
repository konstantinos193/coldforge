use coldforge::prelude::*;

use crate::{AppState, Route};

#[page]
async fn page(State(state): State<AppState>) -> View {
    view! {
        <ul>
            {state.rooms.iter().map(|room| view! {
                <li><a href={Route::RoomsId { id: room.id }}>{&room.name}</a></li>
            }).collect::<Vec<_>>()}
        </ul>
    }
}
