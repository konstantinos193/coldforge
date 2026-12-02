use coldforge::prelude::*;

use crate::AppState;
use crate::components::{Card, CardProps};

#[page]
async fn page(Path(id): Path<u32>, State(state): State<AppState>) -> Result<View> {
    let room = state.rooms.iter().find(|room| room.id == id).ok_or_else(Error::not_found)?;
    Ok(view! {
        <Card title={room.name.clone()}>
            <p>{&room.description}</p>
            <p>"Sleeps " {room.beds} "."</p>
        </Card>
    })
}
