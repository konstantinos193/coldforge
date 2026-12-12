//! Hydration in the browser: walk the DOM the server rendered and bind it.
//!
//! `view!` compiles to calls into this module when it targets `wasm32`. A [`View`] here is not
//! markup but a function that takes the first DOM node of its part of the page, binds what is
//! dynamic in it, and returns the node after it.
//!
//! Static text and elements are only stepped over. Every dynamic part sits between the
//! `<!--[-->` and `<!--]-->` comments the server wrote, so it can be found even when its text
//! would otherwise have merged with its neighbours.
//!
//! `view!` evaluates each `{value}` where it is written, as on the server, and turns it into a
//! [`Part`] at once: a value that never changes becomes an empty part, so the view keeps no
//! borrow of it and `{name.as_str()}` works in an island.

use std::borrow::Cow;
use std::fmt::Display;

use serde::de::DeserializeOwned;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, Event, Node, Text};

use crate::{Memo, Reactive, Signal, effect};

/// The next DOM node to hydrate, or `None` past the last child.
pub type Cursor = Option<Node>;

/// The server's HTML is not what the island expected: the page was changed after it was
/// rendered, or the browser rewrote invalid markup (a `<div>` inside a `<p>`, a `<tr>` outside
/// a `<tbody>`).
#[derive(Debug)]
pub struct Mismatch(pub &'static str);

type Result<T> = std::result::Result<T, Mismatch>;

/// The browser side of a view: hydrates its nodes and returns the node after them.
#[must_use]
pub struct View(Option<Box<dyn FnOnce(Cursor) -> Result<Cursor>>>);

impl View {
    /// A view that hydrates with `f`.
    pub fn new(f: impl FnOnce(Cursor) -> Result<Cursor> + 'static) -> Self {
        Self(Some(Box::new(f)))
    }

    /// A view with no nodes.
    pub fn empty() -> Self {
        Self(None)
    }

    /// Hydrate starting at `at`; returns the node after this view's nodes.
    ///
    /// # Errors
    ///
    /// [`Mismatch`] when the DOM does not have the shape the view was written with.
    pub fn hydrate(self, at: Cursor) -> Result<Cursor> {
        match self.0 {
            Some(f) => f(at),
            None => Ok(at),
        }
    }
}

impl Default for View {
    fn default() -> Self {
        Self::empty()
    }
}

impl std::fmt::Debug for View {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("View")
    }
}

fn is_marker(node: &Node, data: &str) -> bool {
    node.node_type() == Node::COMMENT_NODE && node.node_value().as_deref() == Some(data)
}

/// Step over a static text node.
///
/// # Errors
///
/// When the node is missing or not text.
pub fn text(at: Cursor) -> Result<Cursor> {
    match at {
        Some(node) if node.node_type() == Node::TEXT_NODE => Ok(node.next_sibling()),
        _ => Err(Mismatch("expected text")),
    }
}

/// Step over an element with nothing dynamic inside.
///
/// # Errors
///
/// When the node is missing or not an element.
pub fn skip(at: Cursor) -> Result<Cursor> {
    Ok(element(&at)?.next_sibling())
}

/// The element at the cursor.
///
/// # Errors
///
/// When the node is missing or not an element.
pub fn element(at: &Cursor) -> Result<Element> {
    at.as_ref()
        .and_then(|node| node.dyn_ref::<Element>())
        .cloned()
        .ok_or(Mismatch("expected an element"))
}

/// The first child of `element`, where hydrating its content starts.
#[must_use]
pub fn first_child(element: &Element) -> Cursor {
    element.first_child()
}

/// The node after `element`.
#[must_use]
pub fn next(element: &Element) -> Cursor {
    element.next_sibling()
}

/// Hydrate a dynamic part: `part` binds what is between the markers at the cursor, and
/// hydration goes on after the closing one.
///
/// # Errors
///
/// When the cursor is not at an opening marker, it has no closing one, or `part` fails.
pub fn block(at: Cursor, part: Part) -> Result<Cursor> {
    let open = match at {
        Some(node) if is_marker(&node, "[") => node,
        _ => return Err(Mismatch("expected a dynamic part")),
    };
    if let Some(bind) = part.0 {
        bind(&open)?;
    }
    Ok(closing(&open)?.next_sibling())
}

/// The `<!--]-->` matching the `<!--[-->` at `open`.
fn closing(open: &Node) -> Result<Node> {
    let mut depth = 0_u32;
    let mut node = open.next_sibling();
    while let Some(current) = node {
        if is_marker(&current, "[") {
            depth += 1;
        } else if is_marker(&current, "]") {
            if depth == 0 {
                return Ok(current);
            }
            depth -= 1;
        }
        node = current.next_sibling();
    }
    Err(Mismatch("a dynamic part is not closed"))
}

/// The text node of the dynamic part at `open`, created when the server rendered empty text.
fn text_at(open: &Node) -> Result<Text> {
    let next = open.next_sibling();
    if let Some(text) = next.as_ref().and_then(|n| n.dyn_ref::<Text>()) {
        return Ok(text.clone());
    }
    let parent = open
        .parent_node()
        .ok_or(Mismatch("a dynamic part has no parent"))?;
    let text = Text::new().map_err(|_| Mismatch("cannot create text"))?;
    parent
        .insert_before(&text, next.as_ref())
        .map_err(|_| Mismatch("cannot insert text"))?;
    Ok(text)
}

type Bind = Box<dyn FnOnce(&Node) -> Result<()>>;

/// What hydrating one dynamic part needs: nothing for a value that never changes.
#[must_use]
pub struct Part(Option<Bind>);

impl Part {
    /// Nothing to bind.
    pub const NONE: Self = Self(None);

    fn bind(f: impl FnOnce(&Node) -> Result<()> + 'static) -> Self {
        Self(Some(Box::new(f)))
    }
}

/// A value in a dynamic part of `view!`: `{value}`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be shown in an island",
    label = "not text, a view, a signal or a memo",
    note = "islands show text, numbers, views, signals, memos and `move ||` closures, and \
            `Option`s and `Vec`s of those"
)]
pub trait Hydrate {
    /// Prepare to bind the nodes between the part's opening and closing markers.
    fn prepare(self) -> Part;
}

/// Values that render once on the server and never change in the browser.
macro_rules! static_content {
    ($($t:ty),* $(,)?) => {$(
        impl Hydrate for $t {
            fn prepare(self) -> Part {
                Part::NONE
            }
        }
        impl Hydrate for &$t {
            fn prepare(self) -> Part {
                Part::NONE
            }
        }
    )*};
}

static_content!(
    String,
    char,
    bool,
    (),
    u8,
    u16,
    u32,
    u64,
    u128,
    usize,
    i8,
    i16,
    i32,
    i64,
    i128,
    isize,
    f32,
    f64,
    coldforge_view::Html,
    Cow<'_, str>,
);

impl Hydrate for &str {
    fn prepare(self) -> Part {
        Part::NONE
    }
}

impl Hydrate for View {
    fn prepare(self) -> Part {
        Part::bind(move |open| self.hydrate(open.next_sibling()).map(drop))
    }
}

impl<T: Hydrate> Hydrate for Option<T> {
    fn prepare(self) -> Part {
        match self {
            Some(value) => value.prepare(),
            None => Part::NONE,
        }
    }
}

impl<T: Hydrate> Hydrate for Vec<T> {
    /// Each item is its own dynamic part inside this one.
    fn prepare(self) -> Part {
        let parts: Vec<Part> = self.into_iter().map(Hydrate::prepare).collect();
        if parts.iter().all(|part| part.0.is_none()) {
            return Part::NONE;
        }
        Part::bind(move |open| {
            let mut at = open.next_sibling();
            for part in parts {
                at = block(at, part)?;
            }
            Ok(())
        })
    }
}

impl<T: Display + 'static> Hydrate for Signal<T> {
    fn prepare(self) -> Part {
        Part::bind(move |open| bind_text(open, move || self.with(ToString::to_string)))
    }
}

impl<T: Display + 'static> Hydrate for Memo<T> {
    fn prepare(self) -> Part {
        Part::bind(move |open| bind_text(open, move || self.with(ToString::to_string)))
    }
}

impl<F: Fn() -> T + 'static, T: Display> Hydrate for Reactive<F> {
    fn prepare(self) -> Part {
        let Reactive(f) = self;
        Part::bind(move |open| bind_text(open, move || f().to_string()))
    }
}

fn bind_text(open: &Node, value: impl Fn() -> String + 'static) -> Result<()> {
    let text = text_at(open)?;
    effect(move || {
        let value = value();
        if text.data() != value {
            text.set_data(&value);
        }
    });
    Ok(())
}

type BindAttribute = Box<dyn FnOnce(&Element)>;

/// What binding one attribute needs: nothing for a value that never changes.
#[must_use]
pub struct AttributePart(Option<BindAttribute>);

impl AttributePart {
    /// Nothing to bind.
    pub const NONE: Self = Self(None);
}

/// A value of an attribute written as `name={value}`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be an attribute value in an island",
    label = "not text, a number, a bool, a signal or a memo",
    note = "island attributes take text, numbers, bools, `Option`s of those, signals, memos and \
            `move ||` closures"
)]
pub trait HydrateAttribute {
    /// Prepare to bind attribute `name` of an element to this value.
    fn prepare(self, name: &'static str) -> AttributePart;
}

macro_rules! static_attribute {
    ($($t:ty),* $(,)?) => {$(
        impl HydrateAttribute for $t {
            fn prepare(self, _: &'static str) -> AttributePart {
                AttributePart::NONE
            }
        }
        impl HydrateAttribute for &$t {
            fn prepare(self, _: &'static str) -> AttributePart {
                AttributePart::NONE
            }
        }
        impl HydrateAttribute for Option<$t> {
            fn prepare(self, _: &'static str) -> AttributePart {
                AttributePart::NONE
            }
        }
    )*};
}

static_attribute!(
    String,
    char,
    bool,
    u8,
    u16,
    u32,
    u64,
    u128,
    usize,
    i8,
    i16,
    i32,
    i64,
    i128,
    isize,
    f32,
    f64,
    Cow<'_, str>,
);

impl HydrateAttribute for &str {
    fn prepare(self, _: &'static str) -> AttributePart {
        AttributePart::NONE
    }
}

impl HydrateAttribute for Option<&str> {
    fn prepare(self, _: &'static str) -> AttributePart {
        AttributePart::NONE
    }
}

/// An attribute that follows `read`, which calls its argument with the current value.
fn bind_attribute<T: AttributeValue + ?Sized>(
    name: &'static str,
    read: impl Fn(&dyn Fn(&T)) + 'static,
) -> AttributePart {
    AttributePart(Some(Box::new(move |element: &Element| {
        let element = element.clone();
        effect(move || read(&|value: &T| value.apply(&element, name)));
    })))
}

impl<T: AttributeValue + 'static> HydrateAttribute for Signal<T> {
    fn prepare(self, name: &'static str) -> AttributePart {
        bind_attribute(name, move |apply: &dyn Fn(&T)| {
            self.with(|value| apply(value))
        })
    }
}

impl<T: AttributeValue + 'static> HydrateAttribute for Memo<T> {
    fn prepare(self, name: &'static str) -> AttributePart {
        bind_attribute(name, move |apply: &dyn Fn(&T)| {
            self.with(|value| apply(value))
        })
    }
}

impl<F: Fn() -> T + 'static, T: AttributeValue> HydrateAttribute for Reactive<F> {
    fn prepare(self, name: &'static str) -> AttributePart {
        let Reactive(f) = self;
        bind_attribute(name, move |apply: &dyn Fn(&T)| apply(&f()))
    }
}

/// Bind an attribute of `element` prepared with [`HydrateAttribute::prepare`].
pub fn attr(element: &Element, part: AttributePart) {
    if let Some(bind) = part.0 {
        bind(element);
    }
}

/// A value an attribute can take in the browser: `true` and `false` add and remove it, `None`
/// removes it, anything else sets it as text.
///
/// `value`, `checked` and `selected` are set as properties, which is what the page shows; the
/// attributes only hold the initial state.
pub trait AttributeValue {
    /// Write this value to attribute `name` of `element`.
    fn apply(&self, element: &Element, name: &str);
}

fn is_property(name: &str) -> bool {
    matches!(name, "value" | "checked" | "selected")
}

fn set(element: &Element, name: &str, value: &JsValue, text: Option<&str>) {
    if is_property(name) {
        let _ = js_sys::Reflect::set(element, &JsValue::from_str(name), value);
    } else if let Some(text) = text {
        let _ = element.set_attribute(name, text);
    }
}

impl AttributeValue for bool {
    fn apply(&self, element: &Element, name: &str) {
        if is_property(name) {
            set(element, name, &JsValue::from_bool(*self), None);
        } else if *self {
            let _ = element.set_attribute(name, "");
        } else {
            let _ = element.remove_attribute(name);
        }
    }
}

impl AttributeValue for str {
    fn apply(&self, element: &Element, name: &str) {
        set(element, name, &JsValue::from_str(self), Some(self));
    }
}

impl AttributeValue for String {
    fn apply(&self, element: &Element, name: &str) {
        self.as_str().apply(element, name);
    }
}

impl<T: AttributeValue + ?Sized> AttributeValue for &T {
    fn apply(&self, element: &Element, name: &str) {
        (**self).apply(element, name);
    }
}

impl<T: AttributeValue> AttributeValue for Option<T> {
    fn apply(&self, element: &Element, name: &str) {
        match self {
            Some(value) => value.apply(element, name),
            None => {
                let _ = element.remove_attribute(name);
            }
        }
    }
}

macro_rules! number_attribute {
    ($($t:ty)*) => {$(
        impl AttributeValue for $t {
            fn apply(&self, element: &Element, name: &str) {
                self.to_string().apply(element, name);
            }
        }
    )*};
}

number_attribute!(u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 isize f32 f64 char);

/// Attach `handler` to the `event` of `element` for the life of the page.
pub fn on(element: &Element, event: &str, handler: impl FnMut(Event) + 'static) {
    let closure = Closure::<dyn FnMut(Event)>::new(handler);
    let _ = element.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
    // Islands live as long as the page, so the listener is never removed.
    closure.forget();
}

/// The browser side of `#[island]`: run the island's body, and hydrate its `<cf-island>`
/// element with what it returns.
pub fn island<P>(props: P, body: impl FnOnce(P) -> View) -> View {
    let inner = body(props);
    View::new(move |at| {
        let element = element(&at)?;
        if !element.tag_name().eq_ignore_ascii_case("cf-island") {
            return Err(Mismatch("expected <cf-island>"));
        }
        inner.hydrate(element.first_child())?;
        Ok(element.next_sibling())
    })
}

/// Hydrate the island at `element` from the props the server wrote into it. The islands
/// script calls this, through the export `#[island]` generates, for each island on the page.
pub fn mount<P: DeserializeOwned>(element: Element, name: &str, island: fn(P) -> View) {
    let json = element.get_attribute("data-props").unwrap_or_default();
    let props = match crate::json::from_str(&json) {
        Ok(props) => props,
        Err(error) => return unreadable(name, &error),
    };
    if let Err(Mismatch(problem)) = island(props).hydrate(Some(element.into())) {
        mismatch(name, problem);
    }
}

// Reporting is shared by every island's `mount`, rather than copied into each.
#[inline(never)]
fn unreadable(name: &str, error: &crate::json::Error) {
    report(&format!("island {name}: cannot read its props: {error}"));
}

#[inline(never)]
fn mismatch(name: &str, problem: &str) {
    report(&format!(
        "island {name} does not match the HTML the server sent ({problem}); it stays static"
    ));
}

fn report(message: &str) {
    web_sys::console::error_1(&JsValue::from_str(&format!("coldforge: {message}")));
}
