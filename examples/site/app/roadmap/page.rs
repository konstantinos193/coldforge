use coldforge::prelude::*;

use crate::GITHUB;

pub fn metadata() -> Metadata {
    Metadata::new().title("Roadmap · Coldforge")
}

/// Id, name, status, summary.
const MILESTONES: [(&str, &str, Status, &str); 9] = [
    ("M0", "Decisions and skeleton", Status::Done, "Workspace, CI on Linux, Windows and macOS, the view! syntax."),
    ("M1", "Routing and SSR", Status::Done, "Routes from app/, nested layouts, typed Route, metadata, public files, middleware."),
    ("M2", "Actions", Status::Done, "#[action], ActionForm, CSRF, validation errors, typed redirects."),
    ("M3", "Islands", Status::Planned, "Signals and hydration for the parts of a page that need to run in the browser."),
    ("M4", "Dev loop", Status::InProgress, "coldforge new, dev, build and start with live reload are in. Markup hot reload is next."),
    ("M5", "Streaming and errors", Status::InProgress, "error.rs, not_found.rs, out-of-order streaming with <Await> and loading.rs are in. An in-order mode for readers without JavaScript is next."),
    ("M6", "npm bridge", Status::Planned, "npm components as islands, bundled at build time."),
    ("M7", "Caching and static", Status::InProgress, "Page and data caching with tags and revalidation, and static pages rendered at start, are in. Revalidation across instances is next."),
    ("M8", "Ship v0.1", Status::Planned, "One binary with every asset embedded, published crates, this docs site."),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Done,
    InProgress,
    Planned,
}

impl Status {
    fn class(self) -> &'static str {
        match self {
            Self::Done => "milestone done",
            Self::InProgress => "milestone active",
            Self::Planned => "milestone",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::InProgress => "In progress",
            Self::Planned => "Planned",
        }
    }
}

#[page(static)]
fn page() -> View {
    let done = MILESTONES.iter().filter(|(_, _, status, _)| *status == Status::Done).count();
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
                {MILESTONES.iter().map(|(id, name, status, summary)| {
                    let class = status.class();
                    view! {
                        <li class={class}>
                            <span class="milestone-dot"></span>
                            <div class="milestone-body">
                                <p class="milestone-id">{*id}</p>
                                <h2>{*name}</h2>
                                <p>{*summary}</p>
                            </div>
                            <span class="milestone-status">{status.label()}</span>
                        </li>
                    }
                }).collect::<Vec<_>>()}
            </ol>
        </main>
    }
}
