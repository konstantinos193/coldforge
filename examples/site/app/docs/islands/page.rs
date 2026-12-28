use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Islands · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("setup", "Set up"),
    ("island", "Write an island"),
    ("reactivity", "Signals and views"),
    ("loading", "When it loads"),
    ("actions", "Calling actions"),
    ("size", "Size"),
];

const NEW: &str = "coldforge new my-app --islands";

const COUNTER: &str = r#"// islands/src/lib.rs
use coldforge::prelude::*;

#[island(load = "visible")]
pub fn Counter(start: i32) -> View {
    let count = signal(start);
    view! {
        <button on:click={move |_| count.update(|n| *n -= 1)}>"−"</button>
        <output>{count}</output>
        <button on:click={move |_| count.update(|n| *n += 1)}>"+"</button>
    }
}"#;

const USE: &str = r#"// app/page.rs
use my_app_islands::{Counter, CounterProps};

#[page(static)]
fn page() -> View {
    view! { <h1>"Hello"</h1> <Counter start={3} /> }
}"#;

const REACTIVE: &str = r#"let items = signal(vec![1, 2, 3]);
let total = memo(move || items.with(|items| items.iter().sum::<i32>()));

view! {
    <p hidden={move || items.with(Vec::is_empty)}>"Total: " {total}</p>
    <ul>{each(move || items.get(), |n| *n, |n| view! { <li>{n}</li> })}</ul>
    <button on:click={move |_| items.update(|items| items.push(items.len() as i32 + 1))}>"Add"</button>
}"#;

const ACTION: &str = r#"// islands/src/lib.rs: the server's action, as islands call it
pub const REQUEST_BOOKING: ServerAction<BookingForm> = ServerAction::new("request_booking");

spawn(async move {
    match REQUEST_BOOKING.call(&form).await {
        Ok(done) => notice.set(done.flash("notice").map(str::to_owned)),
        Err(CallError::Invalid(errors)) => name_error.set(errors.error("name").map(str::to_owned)),
        Err(error) => message.set(Some(error.to_string())),
    }
});

// app/rooms/[id]/page.rs: a different name or form type fails to compile
#[action(client = my_app_islands::REQUEST_BOOKING)]
async fn request_booking(Form(form): Form<BookingForm>) -> Result<Redirect> { /* ... */ }"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Islands" toc={TOC}
            prev={Some((Route::DocsJobs, "Jobs and email"))}
            next={Some((Route::DocsNpm, "npm components"))}>
            <p class="lede">
                "Most of a page is HTML from the server. An island is a component that also runs "
                "in the browser, compiled from Rust to WebAssembly: the server renders it, and "
                "the browser takes over that HTML without rendering it again. Pages without an "
                "island load no script at all."
            </p>

            <h2 id="setup">"Set up"</h2>
            <p>
                "Islands live in the app's " <code>"islands/"</code> " crate, so server code "
                "cannot end up in the browser. The build script compiles it to WebAssembly "
                "(feature " <code>"build-islands"</code> ") and embeds it in the binary. It needs "
                <code>"rustup target add wasm32-unknown-unknown"</code> "."
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={NEW} />

            <h2 id="island">"Write an island"</h2>
            <p>
                "An island is a component with " <code>"#[island]"</code> ". Its props are "
                "sent to the browser as JSON, so they derive " <code>"Serialize"</code> " and "
                <code>"Deserialize"</code> ". " <code>"on:click"</code> " and other "
                <code>"on:"</code> " attributes attach listeners."
            </p>
            <Code file="islands/src/lib.rs" code={COUNTER} />
            <Code file="app/page.rs" code={USE} />

            <h2 id="reactivity">"Signals and views"</h2>
            <p>
                <code>"signal"</code> ", " <code>"memo"</code> " and " <code>"effect"</code>
                " make state that updates the page. A signal, a memo or "
                <code>"{move || ...}"</code> " in text or an attribute value follows it; a closure "
                "that returns a view shows and hides markup; " <code>"each"</code>
                " keeps a keyed list, and each row keeps its state when rows move."
            </p>
            <Code code={REACTIVE} />
            <p>
                "From an npm component's " <code>"emit"</code> ", " <code>"on_js_event"</code>
                " hands a typed value to an island; see "
                <a href={Route::DocsNpm}>"npm components"</a> "."
            </p>

            <h2 id="loading">"When it loads"</h2>
            <ul>
                <li><code>"load = \"now\""</code> ", the default: as the page loads."</li>
                <li><code>"load = \"visible\""</code> ": when it nears the viewport."</li>
                <li><code>"load = \"idle\""</code> ": when the browser has nothing else to do."</li>
                <li>
                    <code>"load = \"interaction\""</code> ": on the first click, focus or key "
                    "press, which is replayed once the island is ready."
                </li>
            </ul>

            <h2 id="actions">"Calling actions"</h2>
            <p>
                "A " <code>"ServerAction<T>"</code> " stub calls an " <code>"#[action]"</code>
                " with a typed form, and fetches a CSRF token itself. The action names the "
                "stub with " <code>"client = ..."</code> ", so the two cannot drift apart. "
                "Without JavaScript the same form still posts."
            </p>
            <Code code={ACTION} />

            <h2 id="size">"Size"</h2>
            <p>
                "One bundle holds every island of the app. " <code>"examples/hello"</code>
                "'s six islands are about 58 KB gzipped, script included, under a 60 KB budget "
                "that CI enforces. Release builds run " <code>"wasm-opt"</code>
                " when it is installed, version 116 or later: older ones break the wasm, so "
                "the build skips them with a warning."
            </p>
        </DocPage>
    }
}
