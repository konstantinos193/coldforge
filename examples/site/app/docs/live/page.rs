use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;

pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Live pages · Coldforge")
        .description("Wrap a list in <Live> and every open page updates when the data changes. No WebAssembly and no code in the browser.")
}

const TOC: &[(&str, &str)] = &[
    ("live", "Update a list everywhere"),
    ("who", "Who sees what"),
    ("cached", "On a cached page"),
    ("instances", "Several instances"),
    ("events", "Typed events"),
    ("limits", "Limits"),
];

const LIVE: &str = r#"#[page]
async fn page(State(db): State<Db>) -> Result<View> {
    let rooms = db.rooms().await?;
    Ok(view! {
        <h1>"Rooms"</h1>
        <Live tags=["rooms"]>
            <ul>{rooms.iter().map(|room| view! { <li>{&room.name}</li> }).collect::<Vec<_>>()}</ul>
        </Live>
    })
}

#[action]
async fn add_room(State(db): State<Db>, Form(room): Form<NewRoom>) -> Result<Redirect> {
    db.insert(room).await?;
    revalidate_tag("rooms"); // every open page with the block updates
    Ok(Redirect::back())
}"#;

const EVENTS: &str = r#"// src/lib.rs
use coldforge::live::{Events, Topic};

#[derive(Serialize, Deserialize)]
pub struct Booked { pub hotel: i64, pub guest: String }

pub static BOOKED: Topic<Booked> = Topic::new("booked");

// In an action or a job:
BOOKED.send(&Booked { hotel: 7, guest });

// app/api/booked/route.rs
pub async fn get(user: User, client: ClientIp) -> Events<Booked> {
    BOOKED.events(client).only(move |booked| booked.hotel == user.hotel)
}"#;

const LISTEN: &str = r#"on_server_event("/api/booked", move |booked: Booked| {
    set_last.set(booked.guest);
});"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Live pages" toc={TOC}
            prev={Some((Route::DocsStreaming, "Streaming and loading"))}
            next={Some((Route::DocsActions, "Actions and forms"))}>
            <p class="lede">
                "Two people have the same list open. One adds a row, and the other sees it, "
                "usually in a fraction of a second. You write no code for the browser."
            </p>

            <h2 id="live">"Update a list everywhere"</h2>
            <p>
                "Put the part that changes inside " <code>"<Live tags=[...]>"</code> ". When an "
                "action calls " <code>"revalidate_tag"</code> " with one of those tags, every open "
                "page that shows the block puts the new version in place. If your actions already "
                "revalidate a cache, they need no change."
            </p>
            <Code file="app/rooms/page.rs" code={LIVE} />
            <p>
                "What a visitor is doing is left alone: a block with a field they are typing in "
                "waits until they are done. Tabs in the background do not listen, and catch up when "
                "they are shown again."
            </p>
            <p>
                "Only pages with such a block load the small script behind it. Without JavaScript "
                "the page stays as it was when it loaded."
            </p>

            <h2 id="who">"Who sees what"</h2>
            <p>
                "The server only tells the browser that a tag changed. The browser then asks for "
                "its own page again, with its own cookies, so the guard, the middleware and the "
                "session run as on any visit. A block can never show what the page would not, and "
                "someone who signed out gets nothing more."
            </p>
            <p>
                "The price is that the page renders again for each open browser. Keep slow queries "
                "in " <code>"cached"</code> " with the same tag and they run once for everyone."
            </p>

            <h2 id="cached">"On a cached page"</h2>
            <p>
                "A page kept with " <code>"#[page(cache(...))]"</code> " must carry the block's tags "
                "as well. Otherwise the browser asks again and gets the old copy."
            </p>

            <h2 id="instances">"Several instances"</h2>
            <p>
                "With the " <code>"redis"</code> " feature and " <code>"COLDFORGE_REDIS_URL"</code>
                ", a change on one instance updates the browsers connected to all of them. See "
                <a href={Route::DocsCaching}>"Caching and static pages"</a> "."
            </p>

            <h2 id="events">"Typed events"</h2>
            <p>
                "For something other than HTML, send typed events. A " <code>"Topic"</code>
                " is a named stream; a handler in route.rs decides who may listen, and "
                <code>"only"</code> " leaves out the events that are not for this visitor."
            </p>
            <Code code={EVENTS} />
            <p>"An island listens with the same type, and stops when it leaves the page:"</p>
            <Code file="islands/src/lib.rs" code={LISTEN} />
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "events are not kept. A browser gets the ones sent while it is connected. To show "
                    "the current state of something, use " <code>"<Live>"</code> "."
                </p>
            </Note>

            <h2 id="limits">"Limits"</h2>
            <p>
                "An instance keeps at most 2,000 streams open, and at most 64 for one client "
                "address. Past that a page simply does not update by itself. Streams close when the "
                "app shuts down, and browsers connect again to the next one. Behind a proxy, set "
                <code>"COLDFORGE_TRUSTED_PROXIES"</code> ", or all visitors count as one client."
            </p>
        </DocPage>
    }
}
