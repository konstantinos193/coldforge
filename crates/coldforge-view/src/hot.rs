//! Static HTML that `coldforge dev` replaced while the app runs: markup hot reload.
//!
//! In debug builds every `view!` asks [`template`] for new pieces of its static HTML, by the
//! file, line and column where it is written. Until `coldforge dev` hands some over with
//! [`replace`], that is one relaxed atomic load. Release builds never ask.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

/// New pieces for one block of a `view!`, or none: then it writes what it was compiled with.
#[derive(Clone, Debug, Default)]
pub struct Template(Option<Arc<[String]>>);

impl Template {
    /// No replacement: what release builds use.
    pub const NONE: Self = Self(None);
}

/// One `view!`'s replaced HTML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replaced {
    /// The file, relative to the project (`app/page.rs`), with `/` between folders.
    pub file: String,
    /// The line of the macro's name, from 1, in the file the app was built from.
    pub line: u32,
    /// Its column, from 1.
    pub column: u32,
    /// The pieces of each block: the `view!`, then the children of each component in it.
    pub blocks: Vec<Vec<String>>,
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// A replaced `view!`, with its blocks ready to share with every render.
type Entry = (Replaced, Vec<Arc<[String]>>);

static REPLACED: RwLock<Vec<Entry>> = RwLock::new(Vec::new());

/// Use `replaced` from now on, instead of what was handed over before.
pub fn replace(replaced: Vec<Replaced>) {
    let entries: Vec<_> = replaced
        .into_iter()
        .map(|entry| {
            let blocks = entry
                .blocks
                .iter()
                .map(|pieces| Arc::from(pieces.as_slice()))
                .collect();
            (entry, blocks)
        })
        .collect();
    let active = !entries.is_empty();
    *REPLACED.write().unwrap_or_else(PoisonError::into_inner) = entries;
    ACTIVE.store(active, Ordering::Release);
}

/// The new pieces for block `block` of the `view!` at `id` (`file!():line!():column!()`), if
/// `coldforge dev` handed over exactly `pieces` of them.
#[must_use]
pub fn template(id: &'static str, block: usize, pieces: usize) -> Template {
    if !ACTIVE.load(Ordering::Acquire) {
        return Template::NONE;
    }
    let mut parts = id.rsplitn(3, ':');
    let (Some(column), Some(line), Some(file)) = (parts.next(), parts.next(), parts.next()) else {
        return Template::NONE;
    };
    let (Ok(line), Ok(column)) = (line.parse::<u32>(), column.parse::<u32>()) else {
        return Template::NONE;
    };
    let file = file.replace('\\', "/");
    let replaced = REPLACED.read().unwrap_or_else(PoisonError::into_inner);
    replaced
        .iter()
        .find(|(entry, _)| {
            entry.line == line
                && entry.column == column
                && (file == entry.file || file.ends_with(&format!("/{}", entry.file)))
        })
        .and_then(|(_, blocks)| blocks.get(block))
        .filter(|found| found.len() == pieces)
        .map_or(Template::NONE, |found| Template(Some(Arc::clone(found))))
}

/// Piece `index` of `template`, or `compiled` without a replacement.
#[inline(always)]
#[must_use]
pub fn piece<'a>(template: &'a Template, index: usize, compiled: &'a str) -> &'a str {
    match &template.0 {
        Some(pieces) => pieces.get(index).map_or(compiled, String::as_str),
        None => compiled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_finds_its_pieces_by_file_line_and_column() {
        assert!(template("app/page.rs:3:5", 0, 2).0.is_none());
        replace(vec![Replaced {
            file: "app/page.rs".to_owned(),
            line: 3,
            column: 5,
            blocks: vec![
                vec!["<h1>".to_owned(), "</h1>".to_owned()],
                vec!["<p>".to_owned()],
            ],
        }]);
        let found = template("/home/me/site/app/page.rs:3:5", 0, 2);
        assert_eq!(piece(&found, 0, "<h2>"), "<h1>");
        assert_eq!(piece(&found, 1, "</h2>"), "</h1>");
        assert_eq!(
            piece(&template(r"C:\site\app\page.rs:3:5", 1, 1), 0, "x"),
            "<p>"
        );
        // Another place, another file, or a count that does not match: the compiled HTML.
        for (id, block, pieces) in [
            ("/site/app/page.rs:4:5", 0, 2),
            ("/site/app/other.rs:3:5", 0, 2),
            ("/site/xapp/page.rs:3:5", 0, 2),
            ("/site/app/page.rs:3:5", 0, 3),
            ("/site/app/page.rs:3:5", 2, 1),
        ] {
            assert_eq!(
                piece(&template(id, block, pieces), 0, "same"),
                "same",
                "{id}"
            );
        }
        replace(Vec::new());
        assert!(template("app/page.rs:3:5", 0, 2).0.is_none());
    }
}
