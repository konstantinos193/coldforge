//! Markup hot reload for `coldforge dev`: when a save changes only the HTML inside `view!`s,
//! hand the new HTML to the running app instead of rebuilding it.
//!
//! The app was compiled from the sources as they were when its build started, so every edit is
//! compared with that copy, not with the previous save: `view!`s are known to the app by where
//! they were in it. The edits so far are written to a file the app reads on each request
//! (`COLDFORGE_DEV_TEMPLATES`); a rebuild empties it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Must match `coldforge_server::dev::TEMPLATES_ENV`.
pub const TEMPLATES_ENV: &str = "COLDFORGE_DEV_TEMPLATES";

/// The folders whose `.rs` files are compiled into the app's binary itself. `islands/` is
/// compiled to WebAssembly too, which must match the HTML, so it always rebuilds.
const FOLDERS: [&str; 2] = ["app", "src"];

pub struct Hot {
    project: PathBuf,
    /// Where the edits go, for the app to read.
    file: PathBuf,
    /// The sources the running app was built from, by path relative to the project.
    built: HashMap<String, String>,
    /// The sources being built now: they become `built` once the new app runs.
    building: HashMap<String, String>,
    /// Whether the app has a Tailwind stylesheet, which holds only the classes its last build
    /// found in the source.
    tailwind: bool,
    /// The HTML edited since: for each file, its `view!`s by line and column in `built`.
    edits: BTreeMap<String, Vec<coldforge_markup::hot::Change>>,
}

impl Hot {
    pub fn new(project: &Path, file: PathBuf) -> Self {
        Self {
            project: project.to_path_buf(),
            file,
            built: HashMap::new(),
            building: HashMap::new(),
            tailwind: false,
            edits: BTreeMap::new(),
        }
    }

    /// The file the app reads the edits from.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// A build starts: remember the sources it compiles.
    pub fn build_started(&mut self) {
        self.building = sources(&self.project);
        self.tailwind = coldforge_router::uses_tailwind(&self.project);
    }

    /// The app from that build runs now: the edits were compiled in, so forget them.
    pub fn app_started(&mut self) -> Result<(), String> {
        self.built = std::mem::take(&mut self.building);
        self.edits.clear();
        self.write()
    }

    /// Hand the running app the HTML of `paths`, if every one of them changed only that.
    /// Returns how many `view!`s now differ from the build, or `None` when the app must be
    /// rebuilt: a file other than a `.rs` file in `app/` or `src/` changed, a new file
    /// appeared, code changed, or the HTML has a class that Tailwind has not compiled yet.
    pub fn apply(&mut self, paths: &[PathBuf]) -> Option<usize> {
        if self.built.is_empty() {
            return None;
        }
        let mut edited = BTreeMap::new();
        for path in paths {
            let relative = self.relative(path)?;
            let built = self.built.get(&relative)?;
            let now = std::fs::read_to_string(path).ok()?;
            let changes = coldforge_markup::hot::changes(built, &now)?;
            if self.tailwind && !self.styled(&changes) {
                return None;
            }
            edited.insert(relative, changes);
        }
        for (file, changes) in edited {
            if changes.is_empty() {
                self.edits.remove(&file);
            } else {
                self.edits.insert(file, changes);
            }
        }
        self.write().ok()?;
        Some(self.edits.values().map(Vec::len).sum())
    }

    /// Whether the stylesheet has every class in `changes`: Tailwind writes the rules of the
    /// classes it finds in the source, so those are the ones the built source has somewhere.
    fn styled(&self, changes: &[coldforge_markup::hot::Change]) -> bool {
        changes
            .iter()
            .flat_map(|change| &change.blocks)
            .flat_map(|block| classes(&block.concat()))
            .all(|class| self.built.values().any(|source| has_word(source, &class)))
    }

    /// `path` relative to the project, with `/`, if it is a `.rs` file under `app/` or `src/`.
    fn relative(&self, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(&self.project).ok()?;
        let first = relative.components().next()?.as_os_str().to_str()?;
        if !FOLDERS.contains(&first) || path.extension()? != "rs" {
            return None;
        }
        Some(relative.to_str()?.replace('\\', "/"))
    }

    fn write(&self) -> Result<(), String> {
        let edits: Vec<serde_json::Value> = self
            .edits
            .iter()
            .flat_map(|(file, changes)| {
                changes.iter().map(move |change| {
                    serde_json::json!({
                        "file": file,
                        "line": change.line,
                        "column": change.column,
                        "blocks": change.blocks,
                    })
                })
            })
            .collect();
        let json = serde_json::Value::Array(edits).to_string();
        // Written beside it, then renamed over it, so the app never reads half a file.
        let partial = self.file.with_extension("partial");
        std::fs::write(&partial, json)
            .and_then(|()| std::fs::rename(&partial, &self.file))
            .map_err(|error| format!("cannot write {}: {error}", self.file.display()))
    }
}

/// The classes in the `class="..."` attributes of `html`, as `view!` writes them.
fn classes(html: &str) -> Vec<String> {
    html.split(" class=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .flat_map(str::split_whitespace)
        .map(|class| {
            class
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .replace("&amp;", "&")
        })
        .collect()
}

/// Whether `source` has `class` as a word of its own: `p-4` is not in `sm:p-4` or `p-40`.
fn has_word(source: &str, class: &str) -> bool {
    let edge =
        |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '`'));
    source.match_indices(class).any(|(at, _)| {
        edge(source[..at].chars().next_back()) && edge(source[at + class.len()..].chars().next())
    })
}

/// Every `.rs` file under `app/` and `src/`, by path relative to the project.
fn sources(project: &Path) -> HashMap<String, String> {
    fn visit(dir: &Path, project: &Path, found: &mut HashMap<String, String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if hidden {
                continue;
            }
            if path.is_dir() {
                visit(&path, project, found);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && let (Ok(relative), Ok(source)) =
                    (path.strip_prefix(project), std::fs::read_to_string(&path))
                && let Some(relative) = relative.to_str()
            {
                found.insert(relative.replace('\\', "/"), source);
            }
        }
    }
    let mut found = HashMap::new();
    for folder in FOLDERS {
        visit(&project.join(folder), project, &mut found);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "use coldforge::prelude::*;\n\n#[page]\nfn page() -> View {\n    view! { <h1>\"Hello\"</h1> }\n}\n";

    fn edits(hot: &Hot) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(hot.file()).unwrap()).unwrap()
    }

    #[test]
    fn markup_edits_reach_the_app_and_others_rebuild() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::create_dir_all(root.join("app/about")).unwrap();
        std::fs::create_dir_all(root.join("islands/src")).unwrap();
        let page = root.join("app/about/page.rs");
        std::fs::write(&page, PAGE).unwrap();
        std::fs::write(root.join("islands/src/lib.rs"), PAGE).unwrap();
        let mut hot = Hot::new(root, root.join("templates.json"));
        // Nothing runs yet.
        assert_eq!(hot.apply(std::slice::from_ref(&page)), None);
        hot.build_started();
        hot.app_started().unwrap();
        assert_eq!(edits(&hot), serde_json::json!([]));

        std::fs::write(&page, PAGE.replace("<h1>", "<h1 class=\"big\">")).unwrap();
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(1));
        assert_eq!(
            edits(&hot),
            serde_json::json!([{
                "file": "app/about/page.rs",
                "line": 5,
                "column": 5,
                "blocks": [["<h1 class=\"big\">Hello</h1>"]],
            }])
        );
        // A second edit is still compared with the build.
        std::fs::write(&page, PAGE.replace("\"Hello\"", "\"Hi\"")).unwrap();
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(1));
        assert_eq!(
            edits(&hot)[0]["blocks"],
            serde_json::json!([["<h1>Hi</h1>"]])
        );
        // Back as built: nothing to hand over.
        std::fs::write(&page, PAGE).unwrap();
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(0));
        assert_eq!(edits(&hot), serde_json::json!([]));

        // Code, islands, other files and new files rebuild.
        std::fs::write(&page, PAGE.replace("fn page()", "fn page() -> ()")).unwrap();
        assert_eq!(hot.apply(std::slice::from_ref(&page)), None);
        for other in [
            "islands/src/lib.rs",
            "app/new/page.rs",
            "app/style.css",
            "Cargo.toml",
        ] {
            assert_eq!(hot.apply(&[root.join(other)]), None, "{other}");
        }

        // A rebuild compiles the edits in and forgets them.
        std::fs::write(
            &page,
            PAGE.replace("<h1>", "<h2>").replace("</h1>", "</h2>"),
        )
        .unwrap();
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(1));
        hot.build_started();
        hot.app_started().unwrap();
        assert_eq!(edits(&hot), serde_json::json!([]));
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(0));
    }

    #[test]
    fn a_class_tailwind_has_not_compiled_rebuilds() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("styles")).unwrap();
        let page = root.join("app/page.rs");
        std::fs::write(&page, PAGE.replace("<h1>", "<h1 class=\"p-4 sm:p-8\">")).unwrap();
        std::fs::write(
            root.join("src/ui.rs"),
            "const TONE: &str = \"bg-red-500 [&>p]:mt-2\";\n",
        )
        .unwrap();
        let edit = |class: &str| {
            let tag = format!("<h1 class=\"{class}\">");
            std::fs::write(&page, PAGE.replace("<h1>", &tag)).unwrap();
        };
        let started = || {
            let mut hot = Hot::new(root, root.join("templates.json"));
            hot.build_started();
            hot.app_started().unwrap();
            hot
        };

        // A plain stylesheet does not depend on the markup: any class is a markup edit.
        std::fs::write(root.join("styles/app.css"), "h1 { color: red }").unwrap();
        let mut hot = started();
        edit("bg-fuchsia-600");
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(1));

        std::fs::write(&page, PAGE.replace("<h1>", "<h1 class=\"p-4 sm:p-8\">")).unwrap();
        std::fs::write(root.join("styles/app.css"), "@import \"tailwindcss\";").unwrap();
        let mut hot = started();
        // Classes the build saw anywhere are in the stylesheet, and so is one less.
        for known in ["sm:p-8", "bg-red-500 p-4", "[&>p]:mt-2", ""] {
            edit(known);
            assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(1), "{known}");
        }
        // Others are not, also when they are part of one that is.
        for new in ["bg-fuchsia-600", "p-4 p-8", "bg-red-50", "[&>p]:mt-20"] {
            edit(new);
            assert_eq!(hot.apply(std::slice::from_ref(&page)), None, "{new}");
        }
        // Text can change freely.
        std::fs::write(
            &page,
            PAGE.replace("<h1>", "<h1 class=\"p-4 sm:p-8\">")
                .replace("Hello", "class of 2026"),
        )
        .unwrap();
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(1));
        // The rebuild compiled the new class.
        edit("bg-fuchsia-600");
        let mut hot = started();
        edit("bg-fuchsia-600 p-0");
        assert_eq!(hot.apply(std::slice::from_ref(&page)), None);
        edit("");
        assert_eq!(hot.apply(std::slice::from_ref(&page)), Some(1));
    }
}
