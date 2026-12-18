use std::time::Duration;

use coldforge::prelude::*;
use serde::Serialize;

use hello_islands::{Counter, CounterProps, WeekPicked, WeekPickedProps};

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
    let weeks = occupancy(id);
    Ok(view! {
        <Card title={room.name.clone()}>
            <p>{&room.description}</p>
            <p>"Sleeps " {room.beds} "."</p>
        </Card>
        <h3>"This month"</h3>
        <Await future={availability(state.clone(), id)}>
            <p class="availability">"Checking availability..."</p>
        </Await>
        <h3>"Occupancy"</h3>
        <JsIsland src="./js/Occupancy.jsx" props={Occupancy { room: &room.name, weeks: &weeks }} load="visible" class="occupancy">
            <table>
                <tr><th>"Week"</th><th>"Booked"</th></tr>
                {weeks.iter().map(|week| view! { <tr><td>{&week.week}</td><td>{week.percent} "%"</td></tr> }).collect::<Vec<_>>()}
            </table>
        </JsIsland>
        <WeekPicked />
        <h3>"Guests"</h3>
        <Counter start={1} />
        <h3>"Ask to book it"</h3>
        <ActionForm action={request_booking}>
            {form.message().map(|message| view! { <p class="error">{message}</p> })}
            <input type="hidden" name="room" value={id} />
            <label>"Name " <input name="name" value={form.old("name")} aria-invalid={form.error("name").map(|_| "true")} /></label>
            {form.error("name").map(|error| view! { <p class="error">{error}</p> })}
            <label>"Nights " <input name="nights" inputmode="numeric" value={form.old("nights")} aria-invalid={form.error("nights").map(|_| "true")} /></label>
            {form.error("nights").map(|error| view! { <p class="error">{error}</p> })}
            <button>"Ask"</button>
        </ActionForm>
        <p class="requests">{requests} " requests so far."</p>
    })
}

/// The occupancy chart's props: `<JsIsland>` sends them to the component as JSON.
#[derive(Serialize)]
struct Occupancy<'a> {
    room: &'a str,
    weeks: &'a [Week],
}

#[derive(Serialize)]
struct Week {
    week: String,
    percent: u32,
}

/// The share of nights booked in each of the last eight weeks. Made up, but the same on every
/// visit.
fn occupancy(id: u32) -> Vec<Week> {
    (1..=8)
        .map(|week| Week {
            week: format!("W{week}"),
            percent: (id * 37 + week * 13) % 61 + 30,
        })
        .collect()
}

/// How many nights of the month are still free. It stands in for a slow call to a channel
/// manager: the first visitor gets the page without waiting for it, and this arrives when it is
/// ready. It is then kept for a minute (or until a booking revalidates `rooms`), so later visits
/// show it in place at once.
async fn availability(state: AppState, id: u32) -> View {
    let free = cached(&format!("availability:{id}"), &["rooms"], Duration::from_secs(60), || async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let asked: u32 = state.requests_for(id).iter().map(|request| u32::from(request.nights)).sum();
        30u32.saturating_sub(asked)
    })
    .await;
    view! { <p class="availability">{free} " of 30 nights free."</p> }
}

/// Keeps a booking request, then shows the room again with a note saying so. On bad input, the
/// room's page shows the form again with the errors and what was typed.
///
/// The booking island on `/rooms/{id}/book` calls it too, through `REQUEST_BOOKING`: the same
/// checks and the same write, answered with JSON instead of a page.
#[action(client = hello_islands::REQUEST_BOOKING)]
async fn request_booking(
    State(state): State<AppState>,
    session: Session,
    Form(form): Form<BookingForm>,
) -> Result<Redirect> {
    let request = state.check_booking(&form)?;
    session.flash("notice", format!("Thanks {}, we got your request.", request.name));
    state.request_booking(request);
    // The rooms list and the availability changed.
    revalidate_tag("rooms");
    Ok(Redirect::back())
}
