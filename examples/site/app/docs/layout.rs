use coldforge::axum::http::Uri;
use coldforge::prelude::*;

use crate::Route;

pub fn metadata() -> Metadata {
    Metadata::new().title("Docs · Coldforge")
}

const GROUPS: [(&str, &[(Route, &str)]); 5] = [
    ("Getting started", &[(Route::Docs, "Installation")]),
    (
        "Building your app",
        &[
            (Route::DocsRouting, "Routing"),
            (Route::DocsLinks, "Faster links"),
            (Route::DocsRouteHandlers, "Route handlers"),
            (Route::DocsComponents, "Components"),
            (Route::DocsStreaming, "Streaming and loading"),
            (Route::DocsLive, "Live pages"),
            (Route::DocsActions, "Actions and forms"),
            (Route::DocsSessions, "Sessions"),
            (Route::DocsAccounts, "Accounts and guards"),
            (Route::DocsJobs, "Jobs and email"),
            (Route::DocsIslands, "Islands"),
            (Route::DocsNpm, "npm components"),
            (Route::DocsCaching, "Caching and static pages"),
            (Route::DocsTesting, "Testing"),
        ],
    ),
    (
        "Going to production",
        &[
            (Route::DocsConfiguration, "Configuration"),
            (Route::DocsEncryption, "Security and HTTPS"),
            (Route::DocsDeploying, "Deploying"),
        ],
    ),
    ("Reference", &[(Route::DocsCli, "CLI")]),
    ("Project", &[(Route::Roadmap, "Roadmap")]),
];

/// The docs navigation, with the current page marked.
fn links(path: &str) -> View {
    view! {
        {GROUPS.iter().map(|(group, links)| view! {
            <div class="sidebar-group">
                <p>{*group}</p>
                {links.iter().map(|(route, label)| {
                    let class = if route.href() == path { "active" } else { "" };
                    view! { <a class={class} href={route.href()}>{*label}</a> }
                }).collect::<Vec<_>>()}
            </div>
        }).collect::<Vec<_>>()}
    }
}

#[layout]
async fn layout(children: Children, uri: Uri) -> View {
    let path = uri.path();
    let current = GROUPS
        .iter()
        .flat_map(|(_, links)| links.iter())
        .find(|(route, _)| route.href() == path)
        .map_or("Menu", |(_, label)| *label);
    view! {
        <div class="docs">
            <nav class="sidebar">{links(path)}</nav>
            <details class="docs-menu">
                <summary>
                    <span>"Docs"</span>
                    <span class="docs-menu-current">{current}</span>
                </summary>
                <nav>{links(path)}</nav>
            </details>
            <main class="docs-main">{children}</main>
        </div>
    }
}
