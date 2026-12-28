//! View type, HTML rendering and escaping for Coldforge.
//!
//! Internal to Coldforge: apps depend on the `coldforge` crate, and only that crate's API is
//! covered by its stability promise.
//!
//! A [`View`] is rendered HTML. It is built by the `view!` macro, which turns markup into calls on
//! an [`HtmlWriter`]: static markup is appended as-is (it was escaped at compile time) and every
//! `{expr}` goes through [`Render`] or [`AttributeValue`], which escape it.
//!
//! The only way to put unescaped HTML into a view is [`Html::trusted`].
//!
//! A view can hold a *slot*: the place where a layout puts its children. Layouts and pages render
//! concurrently, each to its own view, and [`View::fill_slot`] composes them afterwards.
//!
//! A view can also hold *form fields*: the place where a form gets the hidden inputs that only
//! the request knows (a CSRF token, the page it was rendered on). The server fills them in with
//! [`View::into_html_with_form_fields`] when it sends the page.
//!
//! Inside an island (see [`enter_island`]) every dynamic part is wrapped in `<!--[-->` and
//! `<!--]-->` comments, so the browser can find it again when it hydrates the island. Outside
//! islands no markers are written.

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt::{self, Write as _};
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

mod attributes;
mod deferred;
#[doc(hidden)]
pub mod hot;
mod metadata;
mod validate;
pub use attributes::{Attributes, SpreadAttributes};
use deferred::Deferred;
pub use deferred::{
    Await, AwaitProps, AwaitPropsBuilder, Awaitable, InOrderPart, IslandKinds, Pending, ViewFuture,
};
pub use metadata::{Head, HeadProps, Metadata};
pub use validate::{FieldRules, Rule, Validate};

#[doc(hidden)]
pub struct MissingProp;

thread_local! {
    static ISLAND_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// The comment opening a dynamic part inside an island.
pub const MARKER_OPEN: &str = "<!--[-->";
/// The comment closing a dynamic part inside an island.
pub const MARKER_CLOSE: &str = "<!--]-->";

/// Mark the current thread as rendering an island until the guard is dropped.
///
/// While it lives, views wrap every dynamic part in hydration markers. Islands render
/// synchronously, so the guard never crosses an `.await`.
#[doc(hidden)]
#[must_use]
pub fn enter_island() -> IslandGuard {
    ISLAND_DEPTH.with(|depth| depth.set(depth.get() + 1));
    IslandGuard {
        _not_send: PhantomData,
    }
}

/// Whether the current thread is rendering an island on the server.
#[doc(hidden)]
#[must_use]
pub fn rendering_island() -> bool {
    ISLAND_DEPTH.with(|depth| depth.get() > 0)
}

/// Call `f`. `view!` renders a `{move || ...}` on the server with this: the closure's current
/// value, once. (Calling it in place would trip Clippy in the user's crate.)
#[doc(hidden)]
pub fn call<T>(f: impl FnOnce() -> T) -> T {
    f()
}

/// Returned by [`enter_island`].
#[doc(hidden)]
pub struct IslandGuard {
    _not_send: PhantomData<*const ()>,
}

impl Drop for IslandGuard {
    fn drop(&mut self) {
        ISLAND_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Which script starts an island: the wasm islands script, or the npm components' loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IslandKind {
    /// An `#[island]` from the app's `islands/` crate.
    Wasm,
    /// A `<JsIsland>`: a component from npm or the app's own JavaScript.
    Js,
    /// A `<Live>` block, which its script keeps up to date.
    Live,
}

/// Rendered HTML, possibly with a slot for children.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct View {
    segments: Vec<Segment>,
}

#[derive(Clone, PartialEq, Eq)]
enum Segment {
    Html(String),
    Slot,
    FormFields,
    Head,
    /// Renders nothing: records that the view contains an island of this kind, so the page
    /// loads the script that starts it.
    Islands(IslandKind),
    /// An `<Await>` block.
    Await(Deferred),
}

impl View {
    /// A view that renders nothing.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            segments: Vec::new(),
        }
    }

    /// A view holding `text`, escaped.
    #[must_use]
    pub fn text(text: &str) -> Self {
        let mut out = HtmlWriter::new();
        out.text(text);
        out.finish()
    }

    /// Whether this view contains a slot for children.
    #[doc(hidden)]
    #[must_use]
    pub fn has_slot(&self) -> bool {
        self.segments.iter().any(|s| matches!(s, Segment::Slot))
    }

    /// Whether this view contains a place for form fields (it renders a form).
    #[doc(hidden)]
    #[must_use]
    pub fn has_form_fields(&self) -> bool {
        self.segments
            .iter()
            .any(|s| matches!(s, Segment::FormFields))
    }

    /// Whether this view contains an island, which needs the islands script to hydrate.
    #[doc(hidden)]
    #[must_use]
    pub fn has_islands(&self) -> bool {
        self.segments
            .iter()
            .any(|s| matches!(s, Segment::Islands(IslandKind::Wasm)))
    }

    /// Whether this view contains a `<JsIsland>`, which needs the npm components' loader.
    #[doc(hidden)]
    #[must_use]
    pub fn has_js_islands(&self) -> bool {
        self.segments
            .iter()
            .any(|s| matches!(s, Segment::Islands(IslandKind::Js)))
    }

    /// Whether this view contains a `<Live>` block, which needs the script that updates it.
    #[doc(hidden)]
    #[must_use]
    pub fn has_live(&self) -> bool {
        self.segments
            .iter()
            .any(|s| matches!(s, Segment::Islands(IslandKind::Live)))
    }

    /// Whether this view contains a `<Head />` placeholder.
    #[doc(hidden)]
    #[must_use]
    pub fn has_head(&self) -> bool {
        self.segments.iter().any(|s| matches!(s, Segment::Head))
    }

    /// Put `child` where this view's first slot is and return the result.
    ///
    /// Any further slots render nothing. If there is no slot, `child` is dropped: a layout that
    /// never renders its children is rejected by `#[layout]` at compile time.
    #[doc(hidden)]
    #[must_use]
    pub fn fill_slot(self, child: View) -> View {
        let mut out = HtmlWriter::new();
        let mut child = Some(child);
        for segment in self.segments {
            match segment {
                Segment::Html(html) => out.raw(&html),
                Segment::Slot => {
                    if let Some(child) = child.take() {
                        out.view(child);
                    }
                }
                other => out.segment(other),
            }
        }
        out.finish()
    }

    #[doc(hidden)]
    #[doc = "Fill the first Head placeholder with metadata; additional placeholders render nothing."]
    #[must_use]
    pub fn fill_head(self, metadata: Metadata) -> Self {
        let mut head = Some(metadata.into_view());
        let mut out = HtmlWriter::new();
        for segment in self.segments {
            match segment {
                Segment::Head => {
                    if let Some(head) = head.take() {
                        out.view(head);
                    }
                }
                other => out.segment(other),
            }
        }
        out.finish()
    }

    /// The HTML as a string. Unfilled slots and form fields render nothing, and `<Await>` blocks
    /// their fallback.
    #[must_use]
    pub fn into_html(self) -> String {
        self.into_html_with_form_fields("")
    }

    /// The HTML as a string, with `fields` (trusted markup) written wherever a form asked for
    /// its fields. Unfilled slots render nothing, and `<Await>` blocks their fallback.
    #[doc(hidden)]
    #[must_use]
    pub fn into_html_with_form_fields(self, fields: &str) -> String {
        match <[Segment; 1]>::try_from(self.segments) {
            Ok([Segment::Html(html)]) => html,
            Ok([Segment::Slot | Segment::Head | Segment::Islands(_)]) => String::new(),
            Ok([Segment::FormFields]) => fields.to_owned(),
            Ok([Segment::Await(deferred)]) => deferred.fallback.into_html_with_form_fields(fields),
            Err(segments) => {
                let mut html = String::new();
                for segment in segments {
                    match segment {
                        Segment::Html(part) => html.push_str(&part),
                        Segment::FormFields => html.push_str(fields),
                        Segment::Slot | Segment::Head | Segment::Islands(_) => {}
                        Segment::Await(deferred) => {
                            html.push_str(&deferred.fallback.into_html_with_form_fields(fields));
                        }
                    }
                }
                html
            }
        }
    }
}

impl fmt::Debug for View {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_list();
        for segment in &self.segments {
            match segment {
                Segment::Html(html) => list.entry(html),
                Segment::Slot => list.entry(&format_args!("<slot>")),
                Segment::FormFields => list.entry(&format_args!("<form fields>")),
                Segment::Head => list.entry(&format_args!("<head>")),
                Segment::Islands(IslandKind::Wasm) => list.entry(&format_args!("<islands>")),
                Segment::Islands(IslandKind::Js) => list.entry(&format_args!("<js islands>")),
                Segment::Islands(IslandKind::Live) => list.entry(&format_args!("<live>")),
                Segment::Await(deferred) => {
                    list.entry(&format_args!("<await fallback={:?}>", deferred.fallback))
                }
            };
        }
        list.finish()
    }
}

/// HTML that is written out without escaping.
///
/// Create it with [`Html::trusted`] only for markup you produced or sanitised yourself. Passing
/// user input here is a cross-site scripting hole.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Html(Cow<'static, str>);

impl Html {
    /// Mark `html` as safe to write without escaping.
    #[must_use]
    pub fn trusted(html: impl Into<Cow<'static, str>>) -> Self {
        Self(html.into())
    }

    /// The raw markup.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Builds a [`View`]. The `view!` macro writes to one of these.
#[derive(Default)]
pub struct HtmlWriter {
    done: Vec<Segment>,
    current: String,
}

impl HtmlWriter {
    /// An empty writer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty writer with room for `capacity` bytes of HTML.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            done: Vec::new(),
            current: String::with_capacity(capacity),
        }
    }

    /// Append markup without escaping. The macro uses this for markup it escaped at compile time.
    pub fn raw(&mut self, html: &str) {
        self.current.push_str(html);
    }

    /// Append `text`, escaped for use as element content or an attribute value.
    pub fn text(&mut self, text: &str) {
        escape_into(&mut self.current, text);
    }

    /// Append a value with its [`fmt::Display`] output escaped.
    pub fn display(&mut self, value: &dyn fmt::Display) {
        // Formatting goes through an escaping adapter, so no temporary String is needed.
        let _ = write!(EscapingWriter(&mut self.current), "{value}");
    }

    /// Append a slot: the place a layout puts its children.
    #[doc(hidden)]
    pub fn slot(&mut self) {
        self.flush();
        self.done.push(Segment::Slot);
    }

    /// Append the place where a form's request-specific hidden inputs go. The server fills it
    /// when it sends the page; anywhere else it renders nothing.
    #[doc(hidden)]
    pub fn form_fields(&mut self) {
        self.flush();
        self.done.push(Segment::FormFields);
    }

    #[doc(hidden)]
    #[doc = "Append a placeholder for merged metadata."]
    pub fn head(&mut self) {
        self.flush();
        self.done.push(Segment::Head);
    }

    /// Record that this view contains an island. Renders nothing.
    #[doc(hidden)]
    pub fn islands(&mut self) {
        self.island_kind(IslandKind::Wasm);
    }

    /// Record that this view contains a `<JsIsland>`. Renders nothing.
    #[doc(hidden)]
    pub fn js_islands(&mut self) {
        self.island_kind(IslandKind::Js);
    }

    /// Record that this view contains a `<Live>` block. Renders nothing.
    #[doc(hidden)]
    pub fn live(&mut self) {
        self.island_kind(IslandKind::Live);
    }

    fn island_kind(&mut self, kind: IslandKind) {
        if !self.done.contains(&Segment::Islands(kind)) {
            self.flush();
            self.done.push(Segment::Islands(kind));
        }
    }

    /// Open a dynamic part: inside an island, write the comment hydration looks for.
    #[doc(hidden)]
    pub fn dynamic_start(&mut self) {
        if rendering_island() {
            self.current.push_str(MARKER_OPEN);
        }
    }

    /// Close a dynamic part opened with [`dynamic_start`](Self::dynamic_start).
    #[doc(hidden)]
    pub fn dynamic_end(&mut self) {
        if rendering_island() {
            self.current.push_str(MARKER_CLOSE);
        }
    }

    /// Append another view, keeping its slots, form fields and `<Await>` blocks.
    pub fn view(&mut self, view: View) {
        for segment in view.segments {
            self.segment(segment);
        }
    }

    pub(crate) fn segment(&mut self, segment: Segment) {
        match segment {
            Segment::Html(html) => self.current.push_str(&html),
            Segment::Slot => self.slot(),
            Segment::FormFields => self.form_fields(),
            Segment::Head => self.head(),
            Segment::Islands(kind) => self.island_kind(kind),
            Segment::Await(deferred) => {
                self.flush();
                self.done.push(Segment::Await(deferred));
            }
        }
    }

    /// Append an attribute: ` name="value"` with the value escaped.
    ///
    /// A URL attribute (`href`, `src`, `action`, ...) whose value would run script or load a
    /// document when followed (`javascript:`, `vbscript:`, and `data:` where it is a
    /// navigation) is written as [`BLOCKED_URL`] instead.
    pub fn attribute(&mut self, name: &str, value: &str) {
        self.attribute_start(name);
        self.text(if blocked_url(name, value) {
            BLOCKED_URL
        } else {
            value
        });
        self.current.push('"');
    }

    /// Append a value-less attribute: ` name`.
    pub fn boolean_attribute(&mut self, name: &str) {
        self.current.push(' ');
        self.current.push_str(name);
    }

    fn attribute_start(&mut self, name: &str) {
        self.current.push(' ');
        self.current.push_str(name);
        self.current.push_str("=\"");
    }

    fn flush(&mut self) {
        if !self.current.is_empty() {
            self.done
                .push(Segment::Html(std::mem::take(&mut self.current)));
        }
    }

    /// Finish building and return the view.
    #[must_use]
    pub fn finish(mut self) -> View {
        self.flush();
        View {
            segments: self.done,
        }
    }
}

/// Escape `text` for use as HTML element content or a quoted attribute value.
#[must_use]
pub fn escape(text: &str) -> Cow<'_, str> {
    if text.bytes().any(needs_escape) {
        let mut out = String::with_capacity(text.len() + 16);
        escape_into(&mut out, text);
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

fn needs_escape(b: u8) -> bool {
    matches!(b, b'&' | b'<' | b'>' | b'"' | b'\'')
}

fn escape_into(out: &mut String, text: &str) {
    let mut last = 0;
    for (i, b) in text.bytes().enumerate() {
        let entity = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#39;",
            _ => continue,
        };
        // `i` is the index of an ASCII byte, so both slices fall on char boundaries.
        out.push_str(&text[last..i]);
        out.push_str(entity);
        last = i + 1;
    }
    out.push_str(&text[last..]);
}

struct EscapingWriter<'a>(&'a mut String);

impl fmt::Write for EscapingWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        escape_into(self.0, s);
        Ok(())
    }
}

/// A value that can appear as content in `view!`: `<p>{value}</p>`.
///
/// Text is escaped. Implement this for your own types to use them directly in markup.
pub trait Render {
    /// Write this value to `out`.
    fn render(&self, out: &mut HtmlWriter);
}

impl Render for View {
    fn render(&self, out: &mut HtmlWriter) {
        out.view(self.clone());
    }
}

impl Render for Html {
    fn render(&self, out: &mut HtmlWriter) {
        out.raw(&self.0);
    }
}

impl Render for str {
    fn render(&self, out: &mut HtmlWriter) {
        out.text(self);
    }
}

impl Render for String {
    fn render(&self, out: &mut HtmlWriter) {
        out.text(self);
    }
}

impl Render for Cow<'_, str> {
    fn render(&self, out: &mut HtmlWriter) {
        out.text(self);
    }
}

impl Render for char {
    fn render(&self, out: &mut HtmlWriter) {
        out.text(self.encode_utf8(&mut [0; 4]));
    }
}

impl Render for bool {
    fn render(&self, out: &mut HtmlWriter) {
        out.raw(if *self { "true" } else { "false" });
    }
}

impl Render for () {
    fn render(&self, _out: &mut HtmlWriter) {}
}

macro_rules! render_number {
    ($($t:ty)*) => {$(
        impl Render for $t {
            fn render(&self, out: &mut HtmlWriter) {
                // Numbers never contain characters that need escaping.
                let _ = write!(out.current, "{self}");
            }
        }

        impl AttributeValue for $t {
            fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
                out.attribute_start(name);
                let _ = write!(out.current, "{self}");
                out.current.push('"');
            }
        }
    )*};
}

render_number!(u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 isize f32 f64);

impl<T: Render + ?Sized> Render for &T {
    fn render(&self, out: &mut HtmlWriter) {
        (**self).render(out);
    }
}

impl<T: Render + ?Sized> Render for Box<T> {
    fn render(&self, out: &mut HtmlWriter) {
        (**self).render(out);
    }
}

impl<T: Render + ?Sized> Render for Rc<T> {
    fn render(&self, out: &mut HtmlWriter) {
        (**self).render(out);
    }
}

impl<T: Render + ?Sized> Render for Arc<T> {
    fn render(&self, out: &mut HtmlWriter) {
        (**self).render(out);
    }
}

impl<T: Render> Render for Option<T> {
    fn render(&self, out: &mut HtmlWriter) {
        if let Some(value) = self {
            value.render(out);
        }
    }
}

impl<T: Render> Render for [T] {
    fn render(&self, out: &mut HtmlWriter) {
        // Inside an island each item is its own dynamic part, so adjacent text items stay
        // separate nodes in the browser.
        for item in self {
            out.dynamic_start();
            item.render(out);
            out.dynamic_end();
        }
    }
}

impl<T: Render, const N: usize> Render for [T; N] {
    fn render(&self, out: &mut HtmlWriter) {
        self.as_slice().render(out);
    }
}

impl<T: Render> Render for Vec<T> {
    fn render(&self, out: &mut HtmlWriter) {
        self.as_slice().render(out);
    }
}

/// A value that can appear as an attribute in `view!`: `<a href={value}>`.
///
/// Strings and numbers write ` name="value"` with the value escaped. `true` writes the bare
/// attribute name and `false` or `None` leave the attribute out, so
/// `<button disabled={busy}>` does what you expect.
pub trait AttributeValue {
    /// Write ` name="..."` (or nothing) to `out`.
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter);
}

impl AttributeValue for str {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        out.attribute(name, self);
    }
}

impl AttributeValue for String {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        out.attribute(name, self);
    }
}

impl AttributeValue for Cow<'_, str> {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        out.attribute(name, self);
    }
}

impl AttributeValue for char {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        out.attribute(name, self.encode_utf8(&mut [0; 4]));
    }
}

impl AttributeValue for bool {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        if *self {
            out.boolean_attribute(name);
        }
    }
}

impl<T: AttributeValue + ?Sized> AttributeValue for &T {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        (**self).render_attribute(name, out);
    }
}

impl<T: AttributeValue> AttributeValue for Option<T> {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        if let Some(value) = self {
            value.render_attribute(name, out);
        }
    }
}

/// What a dynamic URL attribute is written as when its value would run script.
pub const BLOCKED_URL: &str = "about:blank#blocked";

/// Whether `value` for the attribute `name` is a URL a browser would run or navigate to as a
/// document: a `javascript:` or `vbscript:` scheme anywhere a URL is read, and `data:` where the
/// URL is followed as a page (`href`, `action`, `formaction`, `xlink:href`). Browsers drop
/// leading control characters and spaces and tabs or newlines inside the scheme, and compare
/// it without regard to case; so does this. `data:` stays allowed in `src` and `poster`, where
/// it is an image or media and never runs script.
fn blocked_url(name: &str, value: &str) -> bool {
    const URLS: [&str; 7] = [
        "href",
        "src",
        "action",
        "formaction",
        "xlink:href",
        "poster",
        "data",
    ];
    const NAVIGATION_URLS: [&str; 4] = ["href", "action", "formaction", "xlink:href"];
    let is = |list: &[&str]| list.iter().any(|n| name.eq_ignore_ascii_case(n));
    if !is(&URLS) {
        return false;
    }
    let lead = value.trim_start_matches(|c: char| c.is_ascii_control() || c == ' ');
    let mut scheme = String::new();
    let mut closed = false;
    for c in lead.chars() {
        match c {
            '\t' | '\n' | '\r' => {}
            ':' => {
                closed = true;
                break;
            }
            c if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') => {
                scheme.push(c.to_ascii_lowercase());
            }
            _ => return false,
        }
        if scheme.len() > 16 {
            return false;
        }
    }
    if !closed {
        return false;
    }
    match scheme.as_str() {
        "javascript" | "vbscript" => true,
        "data" => is(&NAVIGATION_URLS),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url_attr(name: &str, value: &str) -> String {
        let mut out = HtmlWriter::new();
        out.attribute(name, value);
        out.finish().into_html()
    }

    #[test]
    fn script_urls_are_blocked_in_url_attributes() {
        for value in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "  \u{1}javascript:alert(1)",
            "java\tscr\nipt:alert(1)",
            "vbscript:x",
            "data:text/html,<script>alert(1)</script>",
        ] {
            assert_eq!(
                url_attr("href", value),
                " href=\"about:blank#blocked\"",
                "{value:?}"
            );
        }
        assert_eq!(
            url_attr("SRC", "javascript:x"),
            " SRC=\"about:blank#blocked\""
        );
        assert_eq!(
            url_attr("formaction", "javascript:x"),
            " formaction=\"about:blank#blocked\""
        );
    }

    #[test]
    fn ordinary_urls_and_data_images_pass() {
        assert_eq!(
            url_attr("href", "/a?b=javascript:x"),
            " href=\"/a?b=javascript:x\""
        );
        assert_eq!(
            url_attr("href", "https://example.com"),
            " href=\"https://example.com\""
        );
        assert_eq!(url_attr("href", "#javascript:x"), " href=\"#javascript:x\"");
        assert_eq!(
            url_attr("href", "my javascript: notes"),
            " href=\"my javascript: notes\""
        );
        assert_eq!(
            url_attr("src", "data:image/png;base64,AA"),
            " src=\"data:image/png;base64,AA\""
        );
        assert_eq!(url_attr("title", "javascript:x"), " title=\"javascript:x\"");
        assert_eq!(url_attr("value", "javascript:x"), " value=\"javascript:x\"");
    }

    fn render(value: &dyn Render) -> String {
        let mut out = HtmlWriter::new();
        value.render(&mut out);
        out.finish().into_html()
    }

    fn attr(value: &dyn AttributeValue) -> String {
        let mut out = HtmlWriter::new();
        value.render_attribute("x", &mut out);
        out.finish().into_html()
    }

    #[test]
    fn escapes_text() {
        assert_eq!(
            render(&"<script>alert('x') & \"y\"</script>"),
            "&lt;script&gt;alert(&#39;x&#39;) &amp; &quot;y&quot;&lt;/script&gt;"
        );
        assert_eq!(render(&"Καλημέρα <3"), "Καλημέρα &lt;3");
        assert_eq!(escape("plain"), Cow::Borrowed("plain"));
    }

    #[test]
    fn trusted_html_is_not_escaped() {
        assert_eq!(render(&Html::trusted("<b>hi</b>")), "<b>hi</b>");
    }

    #[test]
    fn renders_numbers_options_and_lists() {
        assert_eq!(render(&42_u32), "42");
        assert_eq!(render(&-1.5_f64), "-1.5");
        assert_eq!(render(&None::<String>), "");
        assert_eq!(render(&vec!["a", "<b>"]), "a&lt;b&gt;");
    }

    #[test]
    fn display_is_escaped() {
        let mut out = HtmlWriter::new();
        out.display(&format_args!("{}", "<i>"));
        assert_eq!(out.finish().into_html(), "&lt;i&gt;");
    }

    #[test]
    fn attribute_values() {
        assert_eq!(attr(&"a\"b"), " x=\"a&quot;b\"");
        assert_eq!(attr(&7_i32), " x=\"7\"");
        assert_eq!(attr(&true), " x");
        assert_eq!(attr(&false), "");
        assert_eq!(attr(&None::<&str>), "");
    }

    #[test]
    fn slots_compose() {
        let mut layout = HtmlWriter::new();
        layout.raw("<main>");
        layout.slot();
        layout.raw("</main>");
        let layout = layout.finish();
        assert!(layout.has_slot());

        let page = View::text("hi & bye");
        let composed = layout.fill_slot(page);
        assert!(!composed.has_slot());
        assert_eq!(composed.into_html(), "<main>hi &amp; bye</main>");
    }

    #[test]
    fn nested_slots_compose_from_the_inside_out() {
        let wrap = |tag: &str| {
            let mut out = HtmlWriter::new();
            out.raw(&format!("<{tag}>"));
            out.slot();
            out.raw(&format!("</{tag}>"));
            out.finish()
        };
        let html = wrap("html")
            .fill_slot(wrap("main").fill_slot(View::text("page")))
            .into_html();
        assert_eq!(html, "<html><main>page</main></html>");
    }

    #[test]
    fn form_fields_survive_composition_and_fill_on_request() {
        let mut form = HtmlWriter::new();
        form.raw("<form>");
        form.form_fields();
        form.raw("</form>");
        let form = form.finish();

        let mut layout = HtmlWriter::new();
        layout.raw("<body>");
        layout.form_fields();
        layout.slot();
        layout.raw("</body>");
        let page = layout.finish().fill_slot(form);

        assert!(page.has_form_fields());
        assert!(!page.has_slot());
        assert_eq!(
            page.clone().into_html_with_form_fields("<i>"),
            "<body><i><form><i></form></body>"
        );
        assert_eq!(page.into_html(), "<body><form></form></body>");
        assert!(!View::text("x").has_form_fields());
    }

    #[test]
    fn markers_only_inside_islands() {
        let render_list = || {
            let mut out = HtmlWriter::new();
            out.dynamic_start();
            vec!["a", "b"].render(&mut out);
            out.dynamic_end();
            out.finish().into_html()
        };
        assert_eq!(render_list(), "ab");
        {
            let _island = enter_island();
            assert!(rendering_island());
            assert_eq!(
                render_list(),
                "<!--[--><!--[-->a<!--]--><!--[-->b<!--]--><!--]-->"
            );
        }
        assert!(!rendering_island());
        assert_eq!(render_list(), "ab");
    }

    #[test]
    fn islands_marker_survives_composition_and_renders_nothing() {
        let mut island = HtmlWriter::new();
        island.islands();
        island.raw("<cf-island></cf-island>");
        island.islands();
        let island = island.finish();
        assert!(island.has_islands());

        let mut layout = HtmlWriter::new();
        layout.raw("<body>");
        layout.head();
        layout.slot();
        layout.raw("</body>");
        let layout = layout.finish();
        assert!(layout.has_head());
        assert!(!layout.has_islands());

        let page = layout.fill_slot(island).fill_head(Metadata::new());
        assert!(page.has_islands());
        assert!(!page.has_head());
        assert_eq!(page.into_html(), "<body><cf-island></cf-island></body>");
    }

    #[test]
    fn js_islands_are_recorded_apart_from_wasm_islands() {
        let mut js = HtmlWriter::new();
        js.js_islands();
        js.raw("<cf-js-island></cf-js-island>");
        js.js_islands();
        let js = js.finish();
        assert!(js.has_js_islands());
        assert!(!js.has_islands());

        let mut both = HtmlWriter::new();
        both.raw("<main>");
        both.view(js);
        both.islands();
        both.raw("</main>");
        let both = both.finish();
        assert!(both.has_js_islands());
        assert!(both.has_islands());
        assert_eq!(
            format!("{both:?}"),
            r#"["<main>", <js islands>, "<cf-js-island></cf-js-island>", <islands>, "</main>"]"#
        );
        assert_eq!(
            both.into_html(),
            "<main><cf-js-island></cf-js-island></main>"
        );
    }

    #[test]
    fn unfilled_slot_renders_nothing() {
        let mut out = HtmlWriter::new();
        out.slot();
        assert_eq!(out.finish().into_html(), "");
    }
}
