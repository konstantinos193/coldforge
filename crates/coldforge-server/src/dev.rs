//! Live reload for `coldforge dev`.
//!
//! `coldforge dev` runs the app with `COLDFORGE_DEV_RELOAD` set to the port of its own event
//! server. When it is set, every page gets a small script that listens there and reloads the page
//! after a rebuild, or shows the compiler's errors when a build fails. Without it, nothing is added:
//! production pages never carry the script.

use std::sync::OnceLock;

/// The environment variable `coldforge dev` sets to its event server's port.
pub const ENV: &str = "COLDFORGE_DEV_RELOAD";

/// The event server's port, when this process runs under `coldforge dev`.
pub(crate) fn port() -> Option<u16> {
    static PORT: OnceLock<Option<u16>> = OnceLock::new();
    *PORT.get_or_init(|| std::env::var(ENV).ok()?.trim().parse().ok())
}

/// Add the live reload script to `html` when running under `coldforge dev`. It carries the
/// response's CSP `nonce`, so the default `Content-Security-Policy` lets it run.
pub(crate) fn inject(html: &mut String, nonce: Option<&str>) {
    if let Some(port) = port() {
        insert_script(html, port, nonce);
    }
}

/// Insert the script for `port` before `</body>`, or at the end when there is none.
fn insert_script(html: &mut String, port: u16, nonce: Option<&str>) {
    // The nonce is base64url, so it needs no escaping inside the attribute.
    let nonce = nonce.map_or_else(String::new, |nonce| format!(" nonce=\"{nonce}\""));
    let script = format!(
        "<script{nonce}>(()=>{{\
let o;\
const s=new EventSource(`${{location.protocol}}//${{location.hostname}}:{port}/_cf/dev`);\
s.addEventListener(\"reload\",()=>location.reload());\
s.addEventListener(\"failed\",e=>{{\
if(!o){{o=document.createElement(\"pre\");\
o.style.cssText=\"position:fixed;inset:0;z-index:2147483647;margin:0;padding:24px;overflow:auto;\
background:rgba(10,10,10,.97);color:#ededed;font:13px/1.6 ui-monospace,Menlo,Consolas,monospace;\
white-space:pre-wrap\";document.body.append(o)}}\
o.textContent=\"coldforge dev: the build failed\\n\\n\"+JSON.parse(e.data)}});\
}})();</script>"
    );
    match html.rfind("</body>") {
        Some(index) => html.insert_str(index, &script),
        None => html.push_str(&script),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_goes_before_the_closing_body_tag() {
        let mut html = "<html><body><p>Hi</p></body></html>".to_owned();
        insert_script(&mut html, 4123, None);
        assert!(html.starts_with("<html><body><p>Hi</p><script>"), "{html}");
        assert!(html.ends_with("</script></body></html>"), "{html}");
        assert!(html.contains(":4123/_cf/dev`"), "{html}");
    }

    #[test]
    fn script_carries_the_csp_nonce() {
        let mut html = "<body></body>".to_owned();
        insert_script(&mut html, 4123, Some("abc_-1"));
        assert!(
            html.starts_with(r#"<body><script nonce="abc_-1">"#),
            "{html}"
        );
    }

    #[test]
    fn script_is_appended_without_a_body_tag() {
        let mut html = "<p>Fragment</p>".to_owned();
        insert_script(&mut html, 9, None);
        assert!(html.starts_with("<p>Fragment</p><script>"), "{html}");
    }

    #[test]
    fn nothing_is_added_outside_coldforge_dev() {
        // The variable is never set by the test runner.
        let mut html = "<body></body>".to_owned();
        inject(&mut html, Some("n"));
        assert_eq!(html, "<body></body>");
    }
}
