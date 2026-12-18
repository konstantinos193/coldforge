//! Markup hot reload end to end: this file is edited as a string, `coldforge-markup` works out
//! the new HTML as `coldforge dev` does, and the views below, compiled from the unedited file,
//! write it. That only holds if the macro and the parser agree on where each `view!` is.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests: panics are failures.

use coldforge::__private::view::hot::{Replaced, replace};
use coldforge::prelude::*;

#[component]
fn Card(title: &'static str, children: View) -> View {
    view! { <section><h2>{title}</h2>{children}</section> }
}

fn page(name: &str) -> View {
    let name = name.to_owned();
    view! {
        <p class="greeting">"Hello, " {name} "!"</p>
        <Card title="Rooms"><em>"Two free"</em></Card>
        <ul>{(1..3).map(|n| coldforge::view! { <li>{n}</li> }).collect::<Vec<_>>()}</ul>
    }
}

fn render() -> String {
    page("Ada").into_html()
}

#[test]
fn edited_markup_is_written_without_recompiling() {
    let before = render();
    assert!(
        before.contains(r#"<p class="greeting">Hello, "#),
        "{before}"
    );

    let source = include_str!("hot_reload.rs");
    let edited = source
        .replacen(
            r#"<p class="greeting">"Hello, ""#,
            r#"<p class="greeting big">"Bonjour, ""#,
            1,
        )
        .replacen(
            r#"<em>"Two free"</em>"#,
            r#"<strong>"Deux libres"</strong>"#,
            1,
        )
        .replacen("<li>{n}</li>", "\n\n<li class=\"n\">{n}</li>", 1);
    let changes = coldforge_markup::hot::changes(source, &edited).expect("only markup changed");
    // The page's view (with the card's children as a second block) and the list item's.
    assert_eq!(changes.len(), 2, "{changes:?}");
    replace(
        changes
            .into_iter()
            .map(|change| Replaced {
                file: "crates/coldforge/tests/hot_reload.rs".to_owned(),
                line: u32::try_from(change.line).unwrap(),
                column: u32::try_from(change.column).unwrap(),
                blocks: change.blocks,
            })
            .collect(),
    );

    let after = render();
    assert!(
        after.contains(r#"<p class="greeting big">Bonjour, "#),
        "{after}"
    );
    assert!(after.contains("<strong>Deux libres</strong>"), "{after}");
    assert!(after.contains(r#"<li class="n">"#), "{after}");
    // The code between still runs: the name, the card's title and both items.
    assert!(after.contains("Ada"), "{after}");
    assert!(after.contains("Rooms"), "{after}");
    assert!(after.contains("2</li>"), "{after}");
    // The component's own view was not edited.
    assert!(after.contains("<section><h2>"), "{after}");

    replace(Vec::new());
    assert_eq!(render(), before);
}
