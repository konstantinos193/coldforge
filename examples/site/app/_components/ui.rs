use coldforge::prelude::*;

use crate::Route;
use crate::highlight::{Lang, highlight};

/// A highlighted code sample, with an optional file name above it.
#[component]
pub fn Code(
    code: &'static str,
    #[prop(optional)] file: &'static str,
    #[prop(optional)] lang: Lang,
) -> View {
    view! {
        <figure class="code">
            {(!file.is_empty()).then(|| view! {
                <figcaption><span class="file-icon"></span>{file}</figcaption>
            })}
            <pre><code>{highlight(code, lang)}</code></pre>
        </figure>
    }
}

/// A one-line shell command in a pill.
#[component]
pub fn Command(command: &'static str) -> View {
    view! {
        <div class="command">
            <span class="prompt">"$"</span>
            <code>{command}</code>
        </div>
    }
}

/// A short note set apart from the text.
#[component]
pub fn Note(children: View) -> View {
    view! { <aside class="note">{children}</aside> }
}

/// One row of a file tree diagram: indent level, name, is it a folder, is it highlighted.
pub type TreeRow = (u8, &'static str, bool, bool);

/// A small file tree, and the URL it serves when `url` is set.
#[component]
pub fn FileTree(rows: &'static [TreeRow], #[prop(optional)] url: &'static str) -> View {
    view! {
        <div class="diagram">
            <div class="tree">
                {rows.iter().map(|(depth, name, folder, on)| {
                    let class = match (*folder, *on) {
                        (true, _) => "row folder",
                        (false, true) => "row file on",
                        (false, false) => "row file",
                    };
                    view! {
                        <div class={class} style={format!("--depth: {depth}")}>
                            <span class="icon"></span>{*name}
                        </div>
                    }
                }).collect::<Vec<_>>()}
            </div>
            {(!url.is_empty()).then(|| view! {
                <span class="arrow"></span>
                <div class="url"><span class="globe"></span>{url}</div>
            })}
        </div>
    }
}

/// A docs page: breadcrumb, title, content, "On this page", and links to its neighbours.
/// `toc` holds each section's `id` and heading.
#[component]
pub fn DocPage(
    section: &'static str,
    title: &'static str,
    toc: &'static [(&'static str, &'static str)],
    #[prop(optional)] prev: Option<(Route, &'static str)>,
    #[prop(optional)] next: Option<(Route, &'static str)>,
    children: View,
) -> View {
    view! {
        <div class="doc">
            <article class="prose">
                <p class="crumbs">"Docs" <span>"/"</span> {section}</p>
                <h1>{title}</h1>
                {children}
                <nav class="pager">
                    {prev.map(|(route, label)| view! {
                        <a class="prev" href={route}><small>"Previous"</small>{label}</a>
                    })}
                    {next.map(|(route, label)| view! {
                        <a class="next" href={route}><small>"Next"</small>{label}</a>
                    })}
                </nav>
            </article>
            <aside class="toc">
                <p>"On this page"</p>
                {toc.iter().map(|(id, label)| view! {
                    <a href={format!("#{id}")}>{*label}</a>
                }).collect::<Vec<_>>()}
                <a class="toc-source" href={crate::GITHUB}>"View source on GitHub"</a>
            </aside>
        </div>
    }
}
