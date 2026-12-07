use coldforge::prelude::*;
use hello_islands::{BookingFields, BookingFieldsProps};

use crate::AppState;
use crate::actions::request_booking;

/// The room's booking form again, with its fields in an island: the same action, called without
/// a page load once the island starts, and posted as a plain form before that or without
/// JavaScript.
#[page]
async fn page(
    Path(id): Path<u32>,
    State(state): State<AppState>,
    form: FormState<request_booking>,
) -> Result<View> {
    let room = state.rooms.iter().find(|room| room.id == id).ok_or_else(Error::not_found)?;
    let old = |field| form.old(field).unwrap_or_default().to_owned();
    let error = |field| form.error(field).map(str::to_owned);
    Ok(view! {
        <h3>"Book the " {&room.name}</h3>
        <ActionForm action={request_booking}>
            <input type="hidden" name="room" value={id} />
            <BookingFields
                room={id}
                name={old("name")}
                nights={old("nights")}
                name_error={error("name")}
                nights_error={error("nights")}
                message={form.message().map(str::to_owned)}
                requests={state.requests_for(id).len()}
            />
        </ActionForm>
    })
}

pub fn metadata() -> Metadata {
    Metadata::new().title("Book a room")
}
