//! The dev indicator for `coldforge dev`.
//!
//! `coldforge dev` runs the app with `COLDFORGE_DEV_RELOAD` set to the port of its own event
//! server. When it is set, every page gets a script that listens there and draws a small badge in a
//! corner of the page: it shows whether a build is running, how long the last one took, and the
//! compiler's errors when one fails, and it reloads the page after a rebuild. Without the variable
//! nothing is added: production pages never carry the script.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use coldforge_view::hot::Replaced;

/// The environment variable `coldforge dev` sets to its event server's port.
pub const ENV: &str = "COLDFORGE_DEV_RELOAD";

/// The environment variable `coldforge dev` sets to the file where it writes markup edited
/// since the build: the HTML of `view!`s whose code did not change.
pub const TEMPLATES_ENV: &str = "COLDFORGE_DEV_TEMPLATES";

/// The file of edited markup, when this process runs under `coldforge dev`.
pub(crate) fn templates_file() -> Option<&'static Path> {
    static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os(TEMPLATES_ENV).map(PathBuf::from))
        .as_deref()
}

/// One `view!`'s new HTML, as `coldforge dev` writes it.
#[derive(serde::Deserialize)]
struct Edited {
    file: String,
    line: u32,
    column: u32,
    blocks: Vec<Vec<String>>,
}

/// Read the file of edited markup, and hand it to the views if it changed since the last
/// request. It is small, and read only under `coldforge dev`. A file that is missing or does
/// not parse means no edits.
pub(crate) fn load_templates(file: &Path) {
    static SEEN: Mutex<Option<Vec<u8>>> = Mutex::new(None);
    let bytes = std::fs::read(file).unwrap_or_default();
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if seen.as_ref() == Some(&bytes) {
        return;
    }
    let edited: Vec<Edited> = serde_json::from_slice(&bytes).unwrap_or_default();
    let first = seen.is_none();
    *seen = Some(bytes);
    coldforge_view::hot::replace(
        edited
            .into_iter()
            .map(|edited| Replaced {
                file: edited.file,
                line: edited.line,
                column: edited.column,
                blocks: edited.blocks,
            })
            .collect(),
    );
    // Cached and static pages hold the old markup, and so may one still rendering: dropped once
    // the new markup is in place, so that whatever began before it is not kept.
    if !first {
        crate::cache::forget_all();
    }
}

pub(crate) async fn templates_layer(request: Request, next: Next) -> Response {
    if let Some(file) = templates_file() {
        load_templates(file);
    }
    next.run(request).await
}

/// The event server's port, when this process runs under `coldforge dev`.
pub(crate) fn port() -> Option<u16> {
    static PORT: OnceLock<Option<u16>> = OnceLock::new();
    *PORT.get_or_init(|| std::env::var(ENV).ok()?.trim().parse().ok())
}

/// The indicator's source. `__COLDFORGE_DEV_PORT__` stands for the event server's port.
const SOURCE: &str = include_str!("dev_indicator.js");

/// The indicator's code, when this process runs under `coldforge dev`.
fn code() -> Option<&'static str> {
    static CODE: OnceLock<Option<String>> = OnceLock::new();
    CODE.get_or_init(|| port().map(code_for)).as_deref()
}

fn code_for(port: u16) -> String {
    SOURCE.replace("__COLDFORGE_DEV_PORT__", &port.to_string())
}

/// The `<script>` element for `code`. It carries the response's CSP `nonce`, so the default
/// `Content-Security-Policy` lets it run, and the indicator passes it on to its own `<style>`.
fn script(code: &str, nonce: Option<&str>) -> String {
    // The nonce is base64url, so it needs no escaping inside the attribute.
    let nonce = nonce.map_or_else(String::new, |nonce| format!(" nonce=\"{nonce}\""));
    format!("<script{nonce}>{code}</script>")
}

/// Add the dev indicator to `html` when running under `coldforge dev`.
pub(crate) fn inject(html: &mut String, nonce: Option<&str>) {
    if let Some(code) = code() {
        insert_script(html, &script(code, nonce));
    }
}

/// Insert `script` before `</body>`, or at the end when there is none.
fn insert_script(html: &mut String, script: &str) {
    match html.rfind("</body>") {
        Some(index) => html.insert_str(index, script),
        None => html.push_str(script),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_goes_before_the_closing_body_tag() {
        let mut html = "<html><body><p>Hi</p></body></html>".to_owned();
        insert_script(&mut html, &script(&code_for(4123), None));
        assert!(html.starts_with("<html><body><p>Hi</p><script>"), "{html}");
        assert!(html.ends_with("</script></body></html>"), "{html}");
    }

    #[test]
    fn script_carries_the_csp_nonce() {
        let mut html = "<body></body>".to_owned();
        insert_script(&mut html, &script(&code_for(4123), Some("abc_-1")));
        assert!(
            html.starts_with(r#"<body><script nonce="abc_-1">"#),
            "{html}"
        );
    }

    #[test]
    fn script_is_appended_without_a_body_tag() {
        let mut html = "<p>Fragment</p>".to_owned();
        insert_script(&mut html, &script(&code_for(9), None));
        assert!(html.starts_with("<p>Fragment</p><script>"), "{html}");
    }

    #[test]
    fn the_port_is_filled_in_and_the_script_cannot_end_early() {
        let element = script(&code_for(4123), None);
        assert!(element.contains("const PORT = 4123;"), "{element}");
        assert!(!element.contains("__COLDFORGE_DEV_PORT__"));
        let body = element
            .strip_prefix("<script>")
            .and_then(|rest| rest.strip_suffix("</script>"))
            .unwrap_or_default();
        assert!(!body.to_ascii_lowercase().contains("</script"));
        assert!(!body.contains("<!--"));
    }

    #[test]
    fn edited_markup_is_read_when_its_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("templates.json");
        let id = "/app/src/../app/page.rs:3:5";
        let piece = || {
            coldforge_view::hot::piece(&coldforge_view::hot::template(id, 0, 1), 0, "old")
                .to_owned()
        };
        std::fs::write(
            &file,
            r#"[{"file":"app/page.rs","line":3,"column":5,"blocks":[["new"]]}]"#,
        )
        .unwrap();
        load_templates(&file);
        assert_eq!(piece(), "new");
        std::fs::write(
            &file,
            r#"[{"file":"app/page.rs","line":3,"column":5,"blocks":[["newer"]]}]"#,
        )
        .unwrap();
        load_templates(&file);
        assert_eq!(piece(), "newer");
        // A rebuild empties it.
        std::fs::write(&file, "[]").unwrap();
        load_templates(&file);
        assert_eq!(piece(), "old");
    }

    #[test]
    fn nothing_is_added_outside_coldforge_dev() {
        // The variable is never set by the test runner.
        let mut html = "<body></body>".to_owned();
        inject(&mut html, Some("n"));
        assert_eq!(html, "<body></body>");
    }
}
