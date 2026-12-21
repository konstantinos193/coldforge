//! Writing the static export: every output planned before the first one is written, and the
//! files of an earlier export removed.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The list of the files an export wrote, kept in its folder so the next export can remove the
/// ones that are gone.
const LIST: &str = ".coldforge-export.json";

/// A file to write, and what it is for messages: `the page /about`.
#[derive(Debug)]
struct Output {
    what: String,
    /// Relative to the export's folder.
    path: PathBuf,
    bytes: Cow<'static, [u8]>,
}

/// Everything an export will write, by where it goes.
#[derive(Debug, Default)]
pub(super) struct Plan(BTreeMap<PathBuf, Output>);

impl Plan {
    /// Plan to write `bytes` for `url`: at `index` in its folder, or at the URL itself when
    /// `index` is empty.
    ///
    /// # Errors
    ///
    /// When the URL cannot be a file, or something else is written there already.
    pub(super) fn add(
        &mut self,
        what: String,
        url: &str,
        index: &str,
        bytes: Cow<'static, [u8]>,
    ) -> io::Result<()> {
        let path = export_path(url, index).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{url} cannot be written as a file"),
            )
        })?;
        let output = Output { what, path, bytes };
        if output.path == Path::new(LIST) {
            return Err(taken(&output, "the export's own list of files"));
        }
        let key = key(&output.path);
        if let Some(other) = self.0.get(&key) {
            // The same page listed twice loses nothing.
            if other.bytes == output.bytes {
                return Ok(());
            }
            return Err(taken(&output, &other.what));
        }
        self.0.insert(key, output);
        Ok(())
    }

    /// Fail when a file would be written where another output needs a folder: a public file
    /// `about` and the page `/about`, which is `about/index.html`.
    fn check_folders(&self) -> io::Result<()> {
        for (key, output) in &self.0 {
            for folder in key.ancestors().skip(1) {
                if let Some(file) = self.0.get(folder) {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!(
                            "{} is exported to {}, and {} needs a folder there ({}): rename one",
                            file.what,
                            shown(&file.path),
                            output.what,
                            shown(&output.path)
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Write everything under `dir`, in place of the export the folder holds. Returns how many
    /// files of that one were removed.
    ///
    /// # Errors
    ///
    /// When two outputs need one place (nothing is written then), or a file cannot be read,
    /// written or removed.
    pub(super) fn write(&self, dir: &Path) -> io::Result<usize> {
        self.check_folders()?;
        std::fs::create_dir_all(dir).map_err(|error| at(dir, &error))?;
        let list = dir.join(LIST);
        let files: Vec<String> = self.0.values().map(|output| shown(&output.path)).collect();
        let before = previous(&list)?;
        // Both exports until this one is complete: if it stops halfway, the next one still
        // knows every file.
        let all: Vec<&String> = before.iter().chain(&files).collect();
        save(&list, &all)?;
        // Removed first: a file may have become a folder, or changed only its case.
        let mut removed = 0;
        for file in &before {
            let path = Path::new(file);
            // Only ever a file inside the folder, whatever the list says.
            let inside = path
                .components()
                .all(|part| matches!(part, Component::Normal(_)));
            let still = self
                .0
                .get(&key(path))
                .is_some_and(|output| output.path == path);
            if inside && !still && remove(dir, path)? {
                removed += 1;
            }
        }
        for output in self.0.values() {
            let path = dir.join(&output.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| at(parent, &error))?;
            }
            std::fs::write(&path, &output.bytes).map_err(|error| at(&path, &error))?;
        }
        save(&list, &files.iter().collect::<Vec<_>>())?;
        Ok(removed)
    }
}

/// What tells two paths apart on this system's usual disks: on Windows and macOS `About` and
/// `about` are one file.
fn key(path: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_owned()
    }
}

fn taken(output: &Output, other: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "{} and {other} are both exported to {}: rename one",
            output.what,
            shown(&output.path)
        ),
    )
}

/// `path` with `/`, on every system.
fn shown(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn at(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// The files an earlier export into this folder wrote. None without a list.
fn previous(list: &Path) -> io::Result<Vec<String>> {
    let text = match std::fs::read_to_string(list) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(at(list, &error)),
    };
    serde_json::from_str(&text).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is not a list of exported files ({error}): empty the folder and export again",
                list.display()
            ),
        )
    })
}

fn save(list: &Path, files: &[&String]) -> io::Result<()> {
    let text = serde_json::to_string_pretty(files)?;
    std::fs::write(list, text).map_err(|error| at(list, &error))
}

/// Remove `file` from `dir`, and the folders it leaves empty. Whether it was there.
fn remove(dir: &Path, file: &Path) -> io::Result<bool> {
    let path = dir.join(file);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(false);
        }
        // Someone put a folder where the file was: not ours to remove.
        Err(_) if path.is_dir() => return Ok(false),
        Err(error) => return Err(at(&path, &error)),
    }
    for folder in file.ancestors().skip(1) {
        // Fails when something is left in it, which then stays.
        if folder.as_os_str().is_empty() || std::fs::remove_dir(dir.join(folder)).is_err() {
            break;
        }
    }
    Ok(true)
}

/// The relative file for `url`: `index` appended to a page's folder, or the asset's own path.
/// `None` for a URL with a query, a parent or hidden segment that a file name cannot hold.
fn export_path(url: &str, index: &str) -> Option<PathBuf> {
    let path = url.strip_prefix('/')?;
    if path.contains(['?', '#', '\\']) {
        return None;
    }
    let mut file = PathBuf::new();
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        let segment = percent_encoding::percent_decode_str(segment)
            .decode_utf8()
            .ok()?;
        if segment == ".." || segment == "." || segment.contains(['/', '\\', '\0']) {
            return None;
        }
        file.push(&*segment);
    }
    if !index.is_empty() {
        file.push(index);
    }
    (!file.as_os_str().is_empty()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(outputs: &[(&str, &str, &str)]) -> io::Result<Plan> {
        let mut plan = Plan::default();
        for (url, index, body) in outputs {
            let what = if index.is_empty() { "file" } else { "page" };
            plan.add(
                format!("the {what} {url}"),
                url,
                index,
                body.as_bytes().to_vec().into(),
            )?;
        }
        Ok(plan)
    }

    /// Every file under `dir`. No folder may be left empty.
    fn files(dir: &Path) -> Vec<String> {
        fn visit(dir: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    let before = found.len();
                    visit(&path, root, found);
                    assert!(found.len() > before, "{} is empty", path.display());
                } else {
                    found.push(shown(path.strip_prefix(root).unwrap()));
                }
            }
        }
        let mut found = Vec::new();
        visit(dir, dir, &mut found);
        found.sort();
        found
    }

    #[test]
    fn exporting_again_removes_what_is_gone_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let first = plan(&[
            ("/", "index.html", "home"),
            ("/blog/old", "index.html", "old post"),
            ("/blog/new", "index.html", "new post"),
            ("/_cf/app.1111.css", "", "a{}"),
            ("/images/logo.svg", "", "<svg/>"),
            ("/feed", "", "a file"),
        ])
        .unwrap();
        assert_eq!(first.write(dir.path()).unwrap(), 0);
        // Files the export did not write, one beside a page that will go.
        std::fs::write(dir.path().join("CNAME"), "example.com").unwrap();
        std::fs::write(dir.path().join("blog/old/notes.txt"), "mine").unwrap();

        // The post, the logo and the old stylesheet are gone; `/feed` is a page now.
        let second = plan(&[
            ("/", "index.html", "home 2"),
            ("/blog/new", "index.html", "new post"),
            ("/_cf/app.2222.css", "", "b{}"),
            ("/feed", "index.html", "a page"),
        ])
        .unwrap();
        assert_eq!(second.write(dir.path()).unwrap(), 4);
        assert_eq!(
            files(dir.path()),
            [
                LIST,
                "CNAME",
                "_cf/app.2222.css",
                "blog/new/index.html",
                "blog/old/notes.txt",
                "feed/index.html",
                "index.html",
            ]
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("index.html")).unwrap(),
            "home 2"
        );
        assert_eq!(
            second.write(dir.path()).unwrap(),
            0,
            "nothing left to remove"
        );
    }

    #[test]
    fn the_list_cannot_remove_files_outside_the_folder() {
        let parent = tempfile::tempdir().unwrap();
        let outside = parent.path().join("outside.txt");
        std::fs::write(&outside, "keep").unwrap();
        let dir = parent.path().join("dist");
        std::fs::create_dir(&dir).unwrap();
        let list = serde_json::json!(["../outside.txt", outside.to_str().unwrap()]);
        std::fs::write(dir.join(LIST), list.to_string()).unwrap();
        let plan = plan(&[("/", "index.html", "home")]).unwrap();
        assert_eq!(plan.write(&dir).unwrap(), 0);
        assert!(outside.exists());

        // A list that is not one stops the export before it writes.
        std::fs::write(dir.join(LIST), "{").unwrap();
        let error = plan.write(&dir).unwrap_err().to_string();
        assert!(error.contains("not a list of exported files"), "{error}");
    }

    #[test]
    fn two_outputs_for_one_place_are_refused_naming_both() {
        let error = plan(&[
            ("/about", "index.html", "the page"),
            ("/about/index.html", "", "the file"),
        ])
        .unwrap_err()
        .to_string();
        assert_eq!(
            error,
            "the file /about/index.html and the page /about are both exported to \
             about/index.html: rename one"
        );
        // One page listed twice is written once.
        let twice = plan(&[("/a", "index.html", "a"), ("/a", "index.html", "a")]).unwrap();
        assert_eq!(twice.0.len(), 1);

        // A file where a page needs a folder: refused before anything is written.
        let dir = tempfile::tempdir().unwrap();
        let error = plan(&[("/about", "", "a file"), ("/about", "index.html", "a page")])
            .unwrap()
            .write(dir.path())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("the file /about") && error.contains("the page /about"),
            "{error}"
        );
        assert!(files(dir.path()).is_empty());
        assert!(plan(&[("/.coldforge-export.json", "", "x")]).is_err());
    }

    #[test]
    fn urls_become_files_inside_the_folder_only() {
        let path = |url: &str, index: &str| export_path(url, index).map(|p| shown(&p));
        assert_eq!(path("/", "index.html").as_deref(), Some("index.html"));
        assert_eq!(
            path("/a/b", "index.html").as_deref(),
            Some("a/b/index.html")
        );
        assert_eq!(
            path("/a/b/", "index.html").as_deref(),
            Some("a/b/index.html")
        );
        assert_eq!(path("/_cf/x.js", "").as_deref(), Some("_cf/x.js"));
        assert_eq!(path("/caf%C3%A9", "").as_deref(), Some("café"));
        for bad in ["a", "/a?b=1", "/../etc", "/%2e%2e/x", "/a%2Fb", "/"] {
            assert_eq!(path(bad, ""), None, "{bad}");
        }
    }
}
