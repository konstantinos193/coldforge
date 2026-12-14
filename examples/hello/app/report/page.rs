use std::time::Duration;

use coldforge::prelude::*;

use crate::AppState;

/// A slow page: it stands in for a report that takes a while to add up. `loading.rs` next to it
/// is shown at once, inside the root layout, and this replaces it when it is done.
#[page]
async fn page(State(state): State<AppState>) -> View {
    tokio::time::sleep(Duration::from_millis(500)).await;
    let rows: Vec<_> = state
        .rooms
        .iter()
        .map(|room| {
            let nights: u32 = state
                .requests_for(room.id)
                .iter()
                .map(|request| u32::from(request.nights))
                .sum();
            (room.name.clone(), nights)
        })
        .collect();
    view! {
        <h1>"This month"</h1>
        <table class="report">
            <tr><th>"Room"</th><th>"Nights asked"</th></tr>
            {rows.into_iter().map(|(name, nights)| view! {
                <tr><td>{name}</td><td>{nights}</td></tr>
            }).collect::<Vec<_>>()}
        </table>
    }
}

pub fn metadata() -> Metadata {
    Metadata::new().title("Monthly report")
}
