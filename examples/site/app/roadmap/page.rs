use coldforge::prelude::*;

use crate::GITHUB;

pub fn metadata() -> Metadata {
    Metadata::new().title("Roadmap · Coldforge")
}

const MILESTONES: [(&str, &str, bool, &str); 9] = [
    ("M0", "Decisions and skeleton", true, "Workspace, CI on Linux, Windows and macOS, the view! syntax."),
    ("M1", "Routing and SSR", true, "Routes from app/, nested layouts, typed Route, metadata, public files, middleware."),
    ("M2", "Actions", true, "#[action], ActionForm, CSRF, validation errors, typed redirects."),
    ("M3", "Islands", false, "Signals and hydration for the parts of a page that need to run in the browser."),
    ("M4", "Dev loop", false, "coldforge new, dev, build and start, with live reload."),
    ("M5", "Streaming and errors", false, "Out-of-order streaming, loading.rs, error.rs and not_found.rs."),
    ("M6", "npm bridge", false, "npm components as islands, bundled at build time."),
    ("M7", "Caching and static", false, "Page and data caching with tags, revalidation, prerendered pages."),
    ("M8", "Ship v0.1", false, "One binary with every asset embedded, published crates, this docs site."),
];

#[page]
fn page() -> View {
    let done = MILESTONES.iter().filter(|(_, _, done, _)| *done).count();
    view! {
        <main class="roadmap">
            <p class="crumbs">"Project"</p>
            <h1>"Roadmap"</h1>
            <p class="lede">
                "Coldforge is built in milestones, each with a clear \"done when\". "
                {done} " of " {MILESTONES.len()} " are done. The full checklist is in "
                <a href={format!("{GITHUB}/blob/main/ROADMAP.md")}>"ROADMAP.md"</a> "."
            </p>
            <div class="progress"><span style={format!("width: {}%", done * 100 / MILESTONES.len())}></span></div>
            <ol class="milestones">
                {MILESTONES.iter().map(|(id, name, done, summary)| {
                    let class = if *done { "milestone done" } else { "milestone" };
                    view! {
                        <li class={class}>
                            <span class="milestone-dot"></span>
                            <div class="milestone-body">
                                <p class="milestone-id">{*id}</p>
                                <h2>{*name}</h2>
                                <p>{*summary}</p>
                            </div>
                            <span class="milestone-status">{if *done { "Done" } else { "Planned" }}</span>
                        </li>
                    }
                }).collect::<Vec<_>>()}
            </ol>
        </main>
    }
}
