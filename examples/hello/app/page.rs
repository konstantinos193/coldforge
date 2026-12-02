use coldforge::prelude::*;

use crate::{AppState, Route};

#[page]
async fn page(State(state): State<AppState>) -> View {
    let first = Route::RoomsId { id: 1 };
    view! {
        <h1>"Hello from Coldforge"</h1>
        <p>"This page was rendered on the server and ships no JavaScript."</p>
        <p>{state.rooms.len()} " rooms are available. " <a href={first}>"See the first one"</a></p>
    }
}
