use coldforge::axum::http::Uri;
use coldforge::prelude::*;

use crate::{GITHUB, Route};

pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Coldforge: server-first web apps in one Rust binary")
        .description("File-based routing, one Rust binary, no Node in production.")
        .open_graph("type", "website")
        .open_graph("title", "Coldforge")
}

#[layout]
async fn layout(children: Children, uri: Uri) -> View {
    let path = uri.path();
    let docs = if path.starts_with("/docs") { "active" } else { "" };
    let roadmap = if path == Route::Roadmap.href() { "active" } else { "" };
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <meta name="theme-color" content="#000000" />
                <Head />
                <link rel="icon" href="/favicon.svg" type="image/svg+xml" />
                <link rel="preconnect" href="https://fonts.googleapis.com" />
                <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin="" />
                <link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&family=JetBrains+Mono:wght@400;500&display=swap" />
                <link rel="stylesheet" href="/styles.css" />
            </head>
            <body>
                <header class="site-header">
                    <div class="header-inner">
                        <a class="brand" href={Route::Home}>
                            <img src="/logo.svg" alt="" width="24" height="24" />
                            <span>"Coldforge"</span>
                            <span class="version">"pre-alpha"</span>
                        </a>
                        <nav class="site-nav">
                            <a class={docs} href={Route::Docs}>"Docs"</a>
                            <a class={roadmap} href={Route::Roadmap}>"Roadmap"</a>
                            <a href={format!("{GITHUB}/tree/main/examples")}>"Examples"</a>
                        </nav>
                        <div class="header-end">
                            <a class="icon-link" href={GITHUB} aria-label="GitHub">"GitHub"</a>
                            <a class="button small light" href={Route::Docs}>"Get started"</a>
                            <details class="menu">
                                <summary aria-label="Menu"><span class="burger"></span></summary>
                                <nav class="menu-panel">
                                    <a href={Route::Home}>"Home"</a>
                                    <a class={docs} href={Route::Docs}>"Docs"</a>
                                    <a class={roadmap} href={Route::Roadmap}>"Roadmap"</a>
                                    <a href={format!("{GITHUB}/tree/main/examples")}>"Examples"</a>
                                    <a href={GITHUB}>"GitHub"</a>
                                </nav>
                            </details>
                        </div>
                    </div>
                </header>
                {children}
                <footer class="site-footer">
                    <div class="footer-inner">
                        <div class="footer-brand">
                            <a class="brand" href={Route::Home}>
                                <img src="/logo.svg" alt="" width="22" height="22" />
                                <span>"Coldforge"</span>
                            </a>
                            <p>"Built with Coldforge. This page ships no JavaScript."</p>
                        </div>
                        <div class="footer-col">
                            <h4>"Learn"</h4>
                            <a href={Route::Docs}>"Getting started"</a>
                            <a href={Route::DocsRouting}>"Routing"</a>
                            <a href={Route::DocsComponents}>"Components"</a>
                            <a href={Route::DocsActions}>"Actions and forms"</a>
                            <a href={Route::DocsDeploying}>"Deploying"</a>
                        </div>
                        <div class="footer-col">
                            <h4>"Project"</h4>
                            <a href={Route::Roadmap}>"Roadmap"</a>
                            <a href={GITHUB}>"GitHub"</a>
                            <a href={format!("{GITHUB}/blob/main/CONTRIBUTING.md")}>"Contributing"</a>
                            <a href={format!("{GITHUB}/blob/main/SECURITY.md")}>"Security"</a>
                        </div>
                        <div class="footer-col">
                            <h4>"License"</h4>
                            <p>"MIT or Apache-2.0, at your option."</p>
                        </div>
                    </div>
                </footer>
            </body>
        </html>
    }
}
