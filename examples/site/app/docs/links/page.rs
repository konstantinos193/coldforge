use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Faster links · Coldforge")
        .description("The browser fetches a page before the click, so links open at once. No script, on by default.")
}

const TOC: &[(&str, &str)] = &[
    ("how", "How it works"),
    ("careful", "What a prefetch never does"),
    ("leave-out", "Leave a link out"),
    ("settings", "Settings"),
    ("transitions", "Page transitions"),
];

const LEAVE_OUT: &str = r#"<a href={Route::Report} data-no-prefetch>"The yearly report"</a>

<nav data-no-prefetch>
    // every link in here
</nav>"#;

const SETTINGS: &str = r#"[links]
prefetch = "moderate"       # off, conservative, moderate or eager
exclude = ["/reports/*"]    # pages never fetched ahead
transitions = false         # a cross-fade between pages"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Faster links" toc={TOC}
            prev={Some((Route::DocsRouting, "Routing"))}
            next={Some((Route::DocsRouteHandlers, "Route handlers"))}>
            <p class="lede">
                "When a visitor rests the pointer on a link, the browser fetches that page. The "
                "click then shows it at once. It is on in every app, needs no code and adds no "
                "script to the page."
            </p>

            <h2 id="how">"How it works"</h2>
            <p>
                "Pages answer with a " <code>"Speculation-Rules"</code> " header, which names a "
                "small file of rules for the browser. Browsers that support it (Chrome, Edge and "
                "others built on Chromium) follow the rules; the rest ignore the header, and "
                "links work there as they always did."
            </p>
            <p>
                "Only the HTML is fetched. Nothing on the page runs until it is opened. Links to "
                "other sites, to files and to Coldforge's own URLs are left alone."
            </p>

            <h2 id="careful">"What a prefetch never does"</h2>
            <p>"A page fetched ahead may never be looked at, so the server is careful with it:"</p>
            <ul>
                <li>"It never uses up a flash message. While one waits, the page is not fetched ahead."</li>
                <li>"It does not make a session last longer."</li>
                <li>"It never reaches a handler in route.rs, which may do something when called."</li>
                <li>"It is never shown after a change: an action's answer makes the browser drop every page it fetched before."</li>
            </ul>
            <p>
                "Do the same in your own pages: a page that writes something when it is viewed, "
                "such as a counter, counts prefetches too. Leave its links out."
            </p>

            <h2 id="leave-out">"Leave a link out"</h2>
            <p>
                "Put " <code>"data-no-prefetch"</code> " on a link, or on an element around several. "
                "Do it for pages that are expensive to render, and for pages that change something."
            </p>
            <Code code={LEAVE_OUT} />

            <h2 id="settings">"Settings"</h2>
            <Code lang={Lang::Toml} file="coldforge.toml" code={SETTINGS} />
            <ul>
                <li><code>"moderate"</code> ", the default, waits until the pointer rests on a link for a moment."</li>
                <li><code>"conservative"</code> " waits until the pointer or a finger goes down on it. It saves less time and wastes almost no requests."</li>
                <li><code>"eager"</code> " fetches at the slightest sign. Use it for a small site of static pages."</li>
                <li><code>"off"</code> " sends no rules at all."</li>
            </ul>
            <p>
                <code>"COLDFORGE_PREFETCH"</code> " and " <code>"COLDFORGE_PAGE_TRANSITIONS"</code>
                " override the file."
            </p>

            <h2 id="transitions">"Page transitions"</h2>
            <p>
                "With " <code>"transitions = true"</code> ", the browser cross-fades from one page "
                "to the next. It is CSS only (" <code>"@view-transition"</code> "), and visitors who "
                "ask their system for less motion do not get it. Name an element with "
                <code>"view-transition-name"</code> " in your stylesheet to have it move from its "
                "place on one page to its place on the next."
            </p>
        </DocPage>
    }
}
