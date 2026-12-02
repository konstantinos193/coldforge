use coldforge::prelude::*;

use crate::components::{Card, CardProps};
use crate::{AppState, BookingForm};

#[page]
async fn page(
    Path(id): Path<u32>,
    State(state): State<AppState>,
    form: FormState<request_booking>,
) -> Result<View> {
    let room = state.rooms.iter().find(|room| room.id == id).ok_or_else(Error::not_found)?;
    let requests = state.requests_for(id).len();
    Ok(view! {
        <Card title={room.name.clone()}>
            <p>{&room.description}</p>
            <p>"Sleeps " {room.beds} "."</p>
        </Card>
        <h3>"Ask to book it"</h3>
        <ActionForm action={request_booking}>
            {form.message().map(|message| view! { <p class="error">{message}</p> })}
            <input type="hidden" name="room" value={id} />
            <label>"Name " <input name="name" value={form.old("name")} /></label>
            {form.error("name").map(|error| view! { <p class="error">{error}</p> })}
            <label>"Nights " <input name="nights" inputmode="numeric" value={form.old("nights")} /></label>
            {form.error("nights").map(|error| view! { <p class="error">{error}</p> })}
            <button>"Ask"</button>
        </ActionForm>
        <p class="requests">{requests} " requests so far."</p>
    })
}

/// Keeps a booking request, then shows the room again. On bad input, the room's page shows the
/// form again with the errors and what was typed.
#[action]
async fn request_booking(
    State(state): State<AppState>,
    Form(form): Form<BookingForm>,
) -> Result<Redirect> {
    state.request_booking(form.validate(&state)?);
    Ok(Redirect::back())
}
