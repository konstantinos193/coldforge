//! The hello example's islands: components that run in the browser too.
//!
//! The server renders them into pages like any component. `coldforge::build()` in the app's
//! `build.rs` also compiles this crate to WebAssembly, and the page hydrates each island from
//! the HTML the server sent.

use coldforge::prelude::*;
use serde::{Deserialize, Serialize};

/// A counter: the server renders the starting value, the browser makes the buttons work.
#[island]
pub fn Counter(start: i32, #[prop(default = 1)] step: i32) -> View {
    counter(start, step)
}

/// The same counter, started only when it scrolls near the viewport (`/counter/lazy`).
#[island(load = "visible")]
pub fn VisibleCounter(start: i32) -> View {
    counter(start, 1)
}

/// The same counter, started on the first hover, focus or touch (`/counter/lazy`).
#[island(load = "interaction")]
pub fn ClickCounter(start: i32) -> View {
    counter(start, 1)
}

/// The same counter, started once the page has loaded and the browser is idle
/// (`/counter/idle`).
#[island(load = "idle")]
pub fn IdleCounter(start: i32) -> View {
    counter(start, 1)
}

fn counter(start: i32, step: i32) -> View {
    let count = signal(start);
    let doubled = memo(move || count.get() * 2);
    view! {
        <div class="counter">
            <button type="button" on:click={move |_| count.update(|n| *n -= step)}>"−"</button>
            <output>{count}</output>
            <button type="button" on:click={move |_| count.update(|n| *n += step)}>"+"</button>
            <p>"Doubled: " {doubled} ". " {move || if count.get() < 0 { "Below zero." } else { "" }}</p>
            <button type="button" disabled={move || count.get() == start} on:click={move |_| count.set(start)}>
                "Reset"
            </button>
        </div>
    }
}

/// What the booking form sends: the island builds one to call the action, and the server's
/// `request_booking` reads one from a plain form post.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookingForm {
    /// The room, from a hidden field.
    pub room: u32,
    /// Who is asking.
    pub name: String,
    /// How many nights, as typed.
    pub nights: String,
}

/// The server's `request_booking` action, as islands call it. The action names this stub with
/// `#[action(client = ...)]`, so a different name or form type fails to compile.
pub const REQUEST_BOOKING: ServerAction<BookingForm> = ServerAction::new("request_booking");

/// The fields of the booking form on `/rooms/{id}/book`, rendered inside the page's
/// `<ActionForm>`.
///
/// Without JavaScript (or before it starts) the form posts as usual, and the page comes back
/// with the errors and old input in these props, or with the notice after a redirect. Once
/// started, pressing "Ask" calls the action with [`REQUEST_BOOKING`] instead: errors appear next
/// to the fields, what was typed stays, and the page does not reload.
#[island(load = "interaction")]
pub fn BookingFields(
    room: u32,
    name: String,
    nights: String,
    name_error: Option<String>,
    nights_error: Option<String>,
    message: Option<String>,
    requests: usize,
) -> View {
    let name_error = signal(name_error);
    let nights_error = signal(nights_error);
    let message = signal(message);
    let notice = signal(None::<String>);
    let requests = signal(requests);
    let sending = signal(false);

    let send = move |event: Event| {
        // The island answers instead of the form: no page load.
        event.prevent_default();
        if sending.get() {
            return;
        }
        // Read the fields as they are now, typing done before the island started included.
        let form = BookingForm {
            room,
            name: form_value(&event, "name").unwrap_or_default(),
            nights: form_value(&event, "nights").unwrap_or_default(),
        };
        sending.set(true);
        spawn(async move {
            match REQUEST_BOOKING.call(&form).await {
                Ok(done) => {
                    name_error.set(None);
                    nights_error.set(None);
                    message.set(None);
                    let thanks = done.flash("notice").unwrap_or("We got your request.");
                    notice.set(Some(thanks.to_owned()));
                    requests.update(|count| *count += 1);
                }
                Err(CallError::Invalid(errors)) => {
                    name_error.set(errors.error("name").map(str::to_owned));
                    nights_error.set(errors.error("nights").map(str::to_owned));
                    message.set(errors.message().map(str::to_owned));
                    notice.set(None);
                }
                Err(error) => {
                    message.set(Some(error.to_string()));
                    notice.set(None);
                }
            }
            sending.set(false);
        });
    };

    view! {
        <p class="error" hidden={move || message.with(Option::is_none)}>
            {move || message.get().unwrap_or_default()}
        </p>
        <label>"Name " <input name="name" value={name} /></label>
        <p class="error" hidden={move || name_error.with(Option::is_none)}>
            {move || name_error.get().unwrap_or_default()}
        </p>
        <label>"Nights " <input name="nights" inputmode="numeric" value={nights} /></label>
        <p class="error" hidden={move || nights_error.with(Option::is_none)}>
            {move || nights_error.get().unwrap_or_default()}
        </p>
        <button disabled={sending} on:click={send}>"Ask"</button>
        <p class="notice" role="status" hidden={move || notice.with(Option::is_none)}>
            {move || notice.get().unwrap_or_default()}
        </p>
        <p class="requests">{requests} " requests so far."</p>
    }
}
