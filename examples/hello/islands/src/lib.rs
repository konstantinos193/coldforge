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

/// A counter whose button holds only an SVG icon, started on the first interaction
/// (`/counter/fields`). A click on the icon before the island has loaded still counts once.
#[island(load = "interaction")]
pub fn IconCounter(start: i32) -> View {
    let count = signal(start);
    view! {
        <div class="icon-counter">
            <output>{count}</output>
            <button type="button" aria-label="Add one" on:click={move |_| count.update(|n| *n += 1)}>
                <svg viewBox="0 0 16 16" width="32" height="32" aria-hidden="true">
                    <path d="M7 1h2v6h6v2H9v6H7V9H1V7h6z" />
                </svg>
            </button>
        </div>
    }
}

/// Form fields and a table an island keeps up to date (`/counter/fields`): a textarea's text,
/// an input whose value can go away, and a cell in a table written without `<tbody>`.
#[island]
pub fn Fields(draft: String, nickname: Option<String>) -> View {
    let draft = signal(draft);
    let nickname = signal(nickname);
    let count = signal(0);
    view! {
        <div class="fields">
            <textarea name="draft" aria-label="Draft">{draft}</textarea>
            <button type="button" class="redraft" on:click={move |_| draft.set("Second draft".to_owned())}>"Redraft"</button>
            <input name="nickname" aria-label="Nickname" value={nickname} />
            <button type="button" class="set" on:click={move |_| nickname.set(Some("Ace".to_owned()))}>"Set"</button>
            <button type="button" class="unset" on:click={move |_| nickname.set(None)}>"Unset"</button>
            <table>
                <tr><th>"Clicks"</th><td class="count">{count}</td></tr>
            </table>
            <button type="button" class="more" on:click={move |_| count.update(|n| *n += 1)}>"More"</button>
        </div>
    }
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
///
/// Its rules are stated here once: the action checks them before it runs, and the inputs on
/// `/rooms/{id}` carry them for the browser.
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
pub struct BookingForm {
    /// The room, from a hidden field.
    pub room: u32,
    /// Who is asking.
    #[validate(required, message = "Tell us your name")]
    pub name: String,
    /// How many nights, as typed.
    #[validate(range(min = 1, max = 14), message = "Choose from 1 to 14 nights")]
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

/// One row of the [`Checklist`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    /// Stays with the task when the list changes: rows are matched by it.
    pub id: u32,
    /// What to do.
    pub text: String,
}

/// A list the browser changes (`/counter/list`): rows are added, removed and moved up, and the
/// whole list hides and shows again.
///
/// Rows are matched by id, so a row that moves keeps its nodes, and whether its box is ticked.
/// "Flag" replaces a task with an edited copy under the same id: the row shows the new text
/// (it reads its item through `each_item`'s signal) and keeps its box as it was.
#[island]
pub fn Checklist(tasks: Vec<Task>) -> View {
    let next = signal(tasks.iter().map(|task| task.id).max().unwrap_or(0) + 1);
    let tasks = signal(tasks);
    let shown = signal(true);
    let left = memo(move || tasks.with(Vec::len));
    let add = move |event: Event| {
        let text = form_value(&event, "task").unwrap_or_default();
        if text.trim().is_empty() {
            return;
        }
        let id = next.get();
        next.set(id + 1);
        tasks.update(|list| list.push(Task { id, text }));
    };
    view! {
        <div class="checklist">
            <p>
                <span class="left">{left}</span>" to do. "
                <button type="button" class="toggle" on:click={move |_| shown.update(|on| *on = !*on)}>
                    {move || if shown.get() { "Hide" } else { "Show" }}
                </button>
            </p>
            {move || shown.get().then(|| view! {
                <ul>
                    {each_item(move || tasks.get(), |task| task.id, move |task| {
                        let id = task.with_untracked(|task| task.id);
                        view! {
                            <li data-id={id}>
                                <input type="checkbox" aria-label="Done" />
                                " " {move || task.with(|task| task.text.clone())} " "
                                <button type="button" class="up" on:click={move |_| tasks.update(|list| move_up(list, id))}>"Up"</button>
                                <button type="button" class="flag" on:click={move |_| tasks.update(|list| mark_urgent(list, id))}>"Flag"</button>
                                <button type="button" class="remove" on:click={move |_| tasks.update(|list| list.retain(|task| task.id != id))}>"Remove"</button>
                            </li>
                        }
                    })}
                </ul>
            })}
            <form>
                <input name="task" aria-label="New task" />
                <button type="button" class="add" on:click={add}>"Add"</button>
            </form>
        </div>
    }
}

fn mark_urgent(list: &mut [Task], id: u32) {
    if let Some(task) = list.iter_mut().find(|task| task.id == id)
        && !task.text.starts_with("Urgent: ")
    {
        task.text = format!("Urgent: {}", task.text);
    }
}

fn move_up(list: &mut [Task], id: u32) {
    if let Some(at) = list.iter().position(|task| task.id == id)
        && at > 0
    {
        list.swap(at - 1, at);
    }
}

/// A week of the occupancy chart, as the npm component emits it when a bar is clicked.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct PickedWeek {
    /// The week's label, like `W1`.
    pub week: String,
    /// How booked it is, in percent.
    pub percent: u32,
}

/// Under the Recharts chart on `/rooms/{id}`: a Rust island told, as a typed `PickedWeek`, which
/// bar the JavaScript component's visitor clicked.
#[island]
pub fn WeekPicked() -> View {
    let picked = signal(None::<PickedWeek>);
    on_js_event("occupancy-week", move |week: PickedWeek| {
        picked.set(Some(week))
    });
    view! {
        <p class="week-picked">
            {move || picked.with(|picked| match picked {
                Some(week) => format!("{}: {}% booked.", week.week, week.percent),
                None => "Click a bar for its week.".to_owned(),
            })}
        </p>
    }
}
