//! Which edits to a Rust file can reach the running app without recompiling.
//!
//! Every `view!` compiles to pieces of static HTML around parts of Rust code. In debug builds
//! each `view!` looks up, by the file, line and column where it is written, whether it was
//! handed new pieces. [`changes`] compares the file the app was built from with the file as
//! it is now: when only the HTML in `view!`s differs, it returns the new pieces, keyed by where
//! each `view!` was in the built file; when anything else changed, `None`, and the app must be
//! rebuilt.

use std::str::FromStr;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

pub use crate::view::Block;

/// A `view!` in a file: where it starts, as `line!()` and `column!()` give it, and its blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    /// The line of the macro's name, from 1.
    pub line: usize,
    /// The column of the macro's name, from 1.
    pub column: usize,
    /// The `view!`, then the children of each component tag in it.
    pub blocks: Vec<Block>,
}

/// New static HTML for one `view!` of the built file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Where the `view!` is in the file the app was built from.
    pub line: usize,
    /// Its column there.
    pub column: usize,
    /// The new pieces of each of its blocks.
    pub blocks: Vec<Vec<String>>,
}

/// A file read as tokens: every `view!` in it, and the rest of the file as text with their
/// content left out.
#[derive(Debug)]
pub struct Parsed {
    /// Every `view!`, outer before inner, in the order they are written.
    pub invocations: Vec<Invocation>,
    /// The file's tokens without the content of any `view!`.
    pub rest: String,
}

/// Find every `view!` (or `path::view!`) in `source`, with the HTML the macro would write.
///
/// # Errors
///
/// When the file does not tokenize, or a `view!`'s markup does not compile.
pub fn parse(source: &str) -> Result<Parsed, String> {
    let tokens = TokenStream::from_str(source).map_err(|e| e.to_string())?;
    let mut invocations = Vec::new();
    let mut rest = String::new();
    walk(tokens, &mut invocations, &mut rest)?;
    Ok(Parsed { invocations, rest })
}

fn walk(
    tokens: TokenStream,
    invocations: &mut Vec<Invocation>,
    rest: &mut String,
) -> Result<(), String> {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let mut i = 0;
    while i < tokens.len() {
        if let (TokenTree::Ident(name), Some(TokenTree::Punct(bang)), Some(TokenTree::Group(body))) =
            (&tokens[i], tokens.get(i + 1), tokens.get(i + 2))
            && name == "view"
            && bang.as_char() == '!'
        {
            let start = path_start(&tokens, i);
            let location = tokens[start].span().start();
            let blocks = crate::view::blocks(body.stream())?;
            invocations.push(Invocation {
                line: location.line,
                column: location.column + 1,
                blocks,
            });
            rest.push_str("view ! { } ");
            // `view!`s nested in this one's code are invocations of their own.
            let mut inner = String::new();
            walk(body.stream(), invocations, &mut inner)?;
            i += 3;
            continue;
        }
        match &tokens[i] {
            TokenTree::Group(group) => {
                let (open, close) = match group.delimiter() {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Brace => ("{", "}"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::None => ("", ""),
                };
                rest.push_str(open);
                rest.push(' ');
                walk(group.stream(), invocations, rest)?;
                rest.push_str(close);
                rest.push(' ');
            }
            token => {
                rest.push_str(&token.to_string());
                rest.push(' ');
            }
        }
        i += 1;
    }
    Ok(())
}

/// The first token of the macro path ending at `tokens[name]`: `coldforge` in
/// `coldforge::view!`, the leading `::` in `::coldforge::view!`.
fn path_start(tokens: &[TokenTree], name: usize) -> usize {
    let mut start = name;
    // Walk back over `segment ::` pairs.
    while start >= 2 {
        let (TokenTree::Punct(second), TokenTree::Punct(first)) =
            (&tokens[start - 1], &tokens[start - 2])
        else {
            break;
        };
        if second.as_char() != ':' || first.as_char() != ':' {
            break;
        }
        match tokens.get(start.wrapping_sub(3)) {
            Some(TokenTree::Ident(_)) if start >= 3 => start -= 3,
            _ => {
                start -= 2;
                break;
            }
        }
    }
    start
}

/// The new HTML for the `view!`s of `built`, the file the running app was compiled from, when
/// `now` differs from it only in that HTML. `None` when anything else changed (code, the number
/// of `view!`s or of their parts, markup that does not compile): then the app must be rebuilt.
/// An empty list means nothing the app shows changed, as after editing a comment.
#[must_use]
pub fn changes(built: &str, now: &str) -> Option<Vec<Change>> {
    let built = parse(built).ok()?;
    let now = parse(now).ok()?;
    if built.rest != now.rest || built.invocations.len() != now.invocations.len() {
        return None;
    }
    let mut changes = Vec::new();
    for (old, new) in built.invocations.iter().zip(&now.invocations) {
        if old.blocks.len() != new.blocks.len()
            || old
                .blocks
                .iter()
                .zip(&new.blocks)
                .any(|(old, new)| old.code != new.code)
        {
            return None;
        }
        if old.blocks != new.blocks {
            changes.push(Change {
                line: old.line,
                column: old.column,
                blocks: new
                    .blocks
                    .iter()
                    .map(|block| block.statics.clone())
                    .collect(),
            });
        }
    }
    Some(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"
use coldforge::prelude::*;

#[page]
async fn page(Path(id): Path<u32>) -> View {
    let items = vec![1, 2];
    view! {
        <h1 class="title">"Room " {id}</h1>
        <Card title="Details">
            <p>"Children"</p>
        </Card>
        <ul>{items.iter().map(|i| view! { <li>{*i}</li> }).collect::<Vec<_>>()}</ul>
    }
}
"#;

    #[test]
    fn finds_every_view_with_its_place_and_html() {
        let parsed = parse(PAGE).unwrap();
        assert_eq!(parsed.invocations.len(), 2);
        let outer = &parsed.invocations[0];
        assert_eq!((outer.line, outer.column), (7, 5));
        assert_eq!(outer.blocks.len(), 2, "{:?}", outer.blocks);
        assert_eq!(
            outer.blocks[0].statics,
            [r#"<h1 class="title">Room "#, "</h1>", "<ul>", "</ul>"]
        );
        assert_eq!(outer.blocks[1].statics, ["<p>Children</p>"]);
        let inner = &parsed.invocations[1];
        assert_eq!((inner.line, inner.column), (12, 35));
        assert_eq!(inner.blocks[0].statics, ["<li>", "</li>"]);
    }

    #[test]
    fn markup_edits_are_changes_and_code_edits_are_not() {
        let markup = PAGE
            .replace(r#""Room ""#, r#""Chambre ""#)
            .replace(r#"class="title""#, r#"class="title big""#)
            .replace(r#""Children""#, r#""Enfants""#)
            // Lines added above move nothing: changes are keyed by the built file.
            .replace("<ul>", "\n\n<ul class=\"list\">");
        let found = changes(PAGE, &markup).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].line, found[0].column), (7, 5));
        assert_eq!(
            found[0].blocks,
            [
                vec![
                    r#"<h1 class="title big">Chambre "#.to_owned(),
                    "</h1>".to_owned(),
                    r#"<ul class="list">"#.to_owned(),
                    "</ul>".to_owned()
                ],
                vec!["<p>Enfants</p>".to_owned()]
            ]
        );
        // The nested view changes alone.
        let inner = changes_of(&PAGE.replace("<li>{*i}</li>", "<li class=\"item\">{*i}</li>"));
        assert_eq!(inner.len(), 1);
        assert_eq!((inner[0].line, inner[0].column), (12, 35));
        // A comment changes nothing the app shows.
        assert!(changes_of(&PAGE.replace("let items", "// note\n    let items")).is_empty());

        for code in [
            PAGE.replace("{id}", "{id + 1}"),
            PAGE.replace("vec![1, 2]", "vec![1, 2, 3]"),
            PAGE.replace("title=\"Details\"", "title=\"Info\""),
            PAGE.replace("<p>\"Children\"</p>", "<p>\"Children\"</p>{id}"),
            PAGE.replace("<li>{*i}</li>", "<li>{*i}{*i}</li>"),
            PAGE.replace("<h1 class", "<1h class"),
            PAGE.to_owned() + "fn more() {}",
        ] {
            assert_eq!(changes(PAGE, &code), None, "{code}");
        }
    }

    fn changes_of(now: &str) -> Vec<Change> {
        changes(PAGE, now).unwrap()
    }

    #[test]
    fn the_path_start_is_where_column_points() {
        let source = "fn f() { let a = coldforge::view! { <p></p> }; let b = ::coldforge::view! { <b></b> }; }";
        let parsed = parse(source).unwrap();
        let columns: Vec<usize> = parsed.invocations.iter().map(|i| i.column).collect();
        assert_eq!(columns, [18, 56]);
    }
}
