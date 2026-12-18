//! Hydration in the browser: walk the DOM the server rendered and bind it, and create the
//! parts that change shape.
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
//!
//! Views can also be created in the browser, when a `{move || ...}` returns a different view or
//! [`each`](crate::each) gets a new item. Each view carries its static markup, written by the
//! macro at compile time with every dynamic part left as an empty pair of markers. Creating it
//! parses that markup once with a `<template>`, then walks it like the server's HTML, and each
//! part fills its own markers. Parts know which they are doing from [`creating`], set while
//! such a view is built, so no HTML rendering code reaches the wasm.

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt::Display;

use serde::de::DeserializeOwned;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Comment, DocumentFragment, Element, Event, HtmlTemplateElement, Node, Text};

use crate::each::{Each, ItemView};
use crate::reactive::has_owner;
use crate::{Memo, Reactive, Scope, Signal, effect, on_cleanup, scope, untrack};

/// The next DOM node to hydrate, or `None` past the last child.
pub type Cursor = Option<Node>;

/// The server's HTML is not what the island expected: the page was changed after it was
/// rendered, or the browser rewrote invalid markup (a `<div>` inside a `<p>`, a `<tr>` outside
/// a `<tbody>`).
#[derive(Debug)]
pub struct Mismatch(pub &'static str);

type Result<T> = std::result::Result<T, Mismatch>;

thread_local! {
    static CREATING: Cell<bool> = const { Cell::new(false) };
}

/// Whether views built now will be created in the browser rather than hydrate the server's
/// HTML: their parts then fill empty markers instead of binding what is between them.
fn creating() -> bool {
    CREATING.with(Cell::get)
}

fn with_creating<R>(on: bool, f: impl FnOnce() -> R) -> R {
    let before = CREATING.with(|flag| flag.replace(on));
    let result = f();
    CREATING.with(|flag| flag.set(before));
    result
}

type Walk = Box<dyn FnOnce(Cursor) -> Result<Cursor>>;

/// The browser side of a view: hydrates its nodes and returns the node after them.
#[must_use]
pub struct View {
    /// The static markup, with an empty pair of markers for each dynamic part.
    html: &'static str,
    walk: Option<Walk>,
}

impl View {
    /// A view whose static markup is `html`, bound by `f`. `view!` writes both.
    pub fn new(html: &'static str, f: impl FnOnce(Cursor) -> Result<Cursor> + 'static) -> Self {
        Self {
            html,
            walk: Some(Box::new(f)),
        }
    }

    /// A view with no nodes.
    pub fn empty() -> Self {
        Self {
            html: "",
            walk: None,
        }
    }

    /// Hydrate starting at `at`; returns the node after this view's nodes.
    ///
    /// # Errors
    ///
    /// [`Mismatch`] when the DOM does not have the shape the view was written with.
    pub fn hydrate(self, at: Cursor) -> Result<Cursor> {
        match self.walk {
            Some(f) => f(at),
            None => Ok(at),
        }
    }

    /// Create this view's nodes, not yet in the page: its markup parsed, then bound.
    fn create(self) -> Result<DocumentFragment> {
        let fragment = parse(self.html)?;
        self.hydrate(fragment.first_child())?;
        Ok(fragment)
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

/// `html` as nodes in a fragment. A `<template>` parses anything, `<tr>` and `<li>` included,
/// without running scripts or loading images.
fn parse(html: &str) -> Result<DocumentFragment> {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or(Mismatch("no document"))?;
    let template = document
        .create_element("template")
        .map_err(|_| Mismatch("cannot create a template"))?
        .unchecked_into::<HtmlTemplateElement>();
    template.set_inner_html(html);
    Ok(template.content())
}

fn is_marker(node: &Node, data: &str) -> bool {
    node.node_type() == Node::COMMENT_NODE && node.node_value().as_deref() == Some(data)
}

fn marker(data: &str) -> Result<Node> {
    Comment::new_with_data(data)
        .map(Into::into)
        .map_err(|_| Mismatch("cannot create a marker"))
}

/// Put `node` right after the opening marker `open`.
fn insert_after(open: &Node, node: &Node) -> Result<()> {
    let parent = open
        .parent_node()
        .ok_or(Mismatch("a dynamic part has no parent"))?;
    parent
        .insert_before(node, open.next_sibling().as_ref())
        .map(drop)
        .map_err(|_| Mismatch("cannot insert nodes"))
}

/// Remove what is between the opening marker `open` and its closing one.
fn clear(open: &Node) -> Result<()> {
    let close = closing(open)?;
    while let Some(node) = open.next_sibling() {
        if node.is_same_node(Some(&close)) {
            break;
        }
        remove(&node)?;
    }
    Ok(())
}

fn remove(node: &Node) -> Result<()> {
    match node.parent_node() {
        Some(parent) => parent
            .remove_child(node)
            .map(drop)
            .map_err(|_| Mismatch("cannot remove nodes")),
        None => Ok(()),
    }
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
    bind(part, &open)?;
    Ok(closing(&open)?.next_sibling())
}

fn bind(part: Part, open: &Node) -> Result<()> {
    match part.0 {
        Some(bind) => bind(open),
        None => Ok(()),
    }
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

/// The text node of the dynamic part at `open`, created when the server rendered empty text
/// or the part is being created.
fn text_at(open: &Node) -> Result<Text> {
    let next = open.next_sibling();
    if let Some(text) = next.as_ref().and_then(|n| n.dyn_ref::<Text>()) {
        return Ok(text.clone());
    }
    let text = Text::new().map_err(|_| Mismatch("cannot create text"))?;
    insert_after(open, &text)?;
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
    note = "islands show text, numbers, views, signals, memos, `each(...)` lists and `move ||` \
            closures, and `Option`s and `Vec`s of those"
)]
pub trait Hydrate {
    /// Prepare to bind the nodes between the part's opening and closing markers.
    fn prepare(self) -> Part;
}

/// Static text: nothing to do when hydrating, a text node to add when creating.
fn static_text(text: impl FnOnce() -> String) -> Part {
    if !creating() {
        return Part::NONE;
    }
    let text = text();
    Part::bind(move |open| {
        let node = Text::new_with_data(&text).map_err(|_| Mismatch("cannot create text"))?;
        insert_after(open, &node)
    })
}

/// Values that render once on the server and never change in the browser.
macro_rules! static_content {
    ($($t:ty),* $(,)?) => {$(
        impl Hydrate for $t {
            fn prepare(self) -> Part {
                static_text(|| self.to_string())
            }
        }
        impl Hydrate for &$t {
            fn prepare(self) -> Part {
                static_text(|| self.to_string())
            }
        }
    )*};
}

static_content!(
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

impl Hydrate for &str {
    fn prepare(self) -> Part {
        static_text(|| self.to_owned())
    }
}

impl Hydrate for () {
    fn prepare(self) -> Part {
        Part::NONE
    }
}

impl Hydrate for &() {
    fn prepare(self) -> Part {
        Part::NONE
    }
}

impl Hydrate for coldforge_view::Html {
    fn prepare(self) -> Part {
        (&self).prepare()
    }
}

impl Hydrate for &coldforge_view::Html {
    fn prepare(self) -> Part {
        if !creating() {
            return Part::NONE;
        }
        let html = self.as_str().to_owned();
        Part::bind(move |open| {
            let nodes = parse(&html)?;
            insert_after(open, &nodes)
        })
    }
}

impl Hydrate for View {
    fn prepare(self) -> Part {
        if creating() {
            Part::bind(move |open| {
                let nodes = self.create()?;
                insert_after(open, &nodes)
            })
        } else {
            Part::bind(move |open| self.hydrate(open.next_sibling()).map(drop))
        }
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
        if creating() {
            return Part::bind(move |open| {
                // Inserted right after `open` one by one, so backwards to end up in order.
                for part in parts.into_iter().rev() {
                    let item = marker("[")?;
                    insert_after(open, &marker("]")?)?;
                    insert_after(open, &item)?;
                    bind(part, &item)?;
                }
                Ok(())
            });
        }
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

/// What a `{move || ...}` in an island can return.
///
/// Text and numbers update one text node in place. A [`View`], an `Option` or a `Vec` changes
/// shape: when the closure reruns, what it showed before is removed, with the signals and
/// effects it created, and what it returns now is created in its place.
#[diagnostic::on_unimplemented(
    message = "a `move ||` closure in an island cannot return `{Self}`",
    label = "not text, a number or a view",
    note = "closures in islands return text, numbers or views, or `Option`s and `Vec`s of those; \
            call `.to_string()` on other values"
)]
pub trait Content: Hydrate + Sized + 'static {
    /// Bind a closure returning this type to its part.
    #[doc(hidden)]
    fn reactive(f: impl Fn() -> Self + 'static) -> Part {
        structure(f)
    }
}

macro_rules! text_content {
    ($($t:ty),* $(,)?) => {$(
        impl Content for $t {
            fn reactive(f: impl Fn() -> Self + 'static) -> Part {
                Part::bind(move |open| bind_text(open, move || f().to_string()))
            }
        }
    )*};
}

text_content!(
    String,
    &'static str,
    Cow<'static, str>,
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
);

impl Content for View {}
impl Content for coldforge_view::Html {}
impl Content for () {}
impl<T: Content> Content for Option<T> {}
impl<T: Content> Content for Vec<T> {}

impl<F: Fn() -> T + 'static, T: Content> Hydrate for Reactive<F> {
    fn prepare(self) -> Part {
        T::reactive(self.0)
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

/// A part whose shape follows `f`: the first run binds what is there (the server's HTML, or a
/// view being created), and every later run replaces it with a view created from scratch.
///
/// The effect owns what each run creates, so a rerun disposes the last run's signals and
/// effects, and removes its event listeners, before building the next.
fn structure<T: Hydrate + 'static>(f: impl Fn() -> T + 'static) -> Part {
    let created = creating();
    Part::bind(move |open| {
        let open = open.clone();
        let mut first = true;
        effect(move || {
            let create = created || !first;
            let result = if first { Ok(()) } else { clear(&open) };
            first = false;
            let result = result.and_then(|()| bind(with_creating(create, || f().prepare()), &open));
            if let Err(Mismatch(problem)) = result {
                report(&["a reactive part cannot update (", problem, ")"].concat());
            }
        });
        Ok(())
    })
}

/// One item of an [`each`](crate::each) list in the page.
struct Row<Key, T> {
    key: Key,
    open: Node,
    close: Node,
    scope: Scope,
    /// For [`each_item`](crate::each_item): where a kept row gets its new item.
    item: Option<Signal<T>>,
}

impl<I, K, F, T, Key> Hydrate for Each<I, K, F>
where
    I: Fn() -> Vec<T> + 'static,
    K: Fn(&T) -> Key + 'static,
    F: ItemView<T> + 'static,
    F::View: Hydrate,
    Key: PartialEq + 'static,
    T: 'static,
{
    fn prepare(self) -> Part {
        let created = creating();
        let Each { items, key, view } = self;
        Part::bind(move |open| {
            let open = open.clone();
            // Owns every row's scope. It belongs to whatever owns the list, so rows live across
            // the list's reruns, and go when the list does.
            let ((), list) = scope(|| ());
            let mut rows: Vec<Row<Key, T>> = Vec::new();
            let mut first = true;
            effect(move || {
                let values = items();
                let hydrating = first && !created;
                first = false;
                let old = std::mem::take(&mut rows);
                let result = untrack(|| {
                    if hydrating {
                        hydrate_rows(&open, values, &key, &view, &list)
                    } else {
                        update_rows(&open, values, old, &key, &view, &list)
                    }
                });
                match result {
                    Ok(new) => rows = new,
                    Err(Mismatch(problem)) => {
                        report(&["a list cannot update (", problem, ")"].concat());
                    }
                }
            });
            Ok(())
        })
    }
}

/// Bind the row's view of `value`, built for hydrating or for creating, at the row's opening
/// marker, with everything it creates owned by a new scope inside `list`.
fn row<T, F>(
    view: &F,
    value: T,
    open: &Node,
    create: bool,
    list: &Scope,
) -> Result<(Scope, Option<Signal<T>>)>
where
    F: ItemView<T>,
    F::View: Hydrate,
{
    let ((result, item), row) = list.within(|| {
        scope(|| {
            let (part, item) = with_creating(create, || {
                let (view, item) = view.build(value);
                (view.prepare(), item)
            });
            (bind(part, open), item)
        })
    });
    result.map(|()| (row, item))
}

fn hydrate_rows<T, Key, F>(
    open: &Node,
    values: Vec<T>,
    key: &impl Fn(&T) -> Key,
    view: &F,
    list: &Scope,
) -> Result<Vec<Row<Key, T>>>
where
    F: ItemView<T>,
    F::View: Hydrate,
{
    let mut at = open.next_sibling();
    let mut rows = Vec::with_capacity(values.len());
    for value in values {
        let item = match at {
            Some(node) if is_marker(&node, "[") => node,
            _ => return Err(Mismatch("expected a list item")),
        };
        let close = closing(&item)?;
        let key = key(&value);
        let (scope, signal) = row(view, value, &item, false, list)?;
        at = close.next_sibling();
        rows.push(Row {
            key,
            open: item,
            close,
            scope,
            item: signal,
        });
    }
    Ok(rows)
}

fn update_rows<T: 'static, Key: PartialEq, F>(
    open: &Node,
    values: Vec<T>,
    old: Vec<Row<Key, T>>,
    key: &impl Fn(&T) -> Key,
    view: &F,
    list: &Scope,
) -> Result<Vec<Row<Key, T>>>
where
    F: ItemView<T>,
    F::View: Hydrate,
{
    let mut old: Vec<Option<Row<Key, T>>> = old.into_iter().map(Some).collect();
    // Kept rows' new items, set once the list is in place.
    let mut updates = Vec::new();
    let mut rows = Vec::with_capacity(values.len());
    for value in values {
        let key = key(&value);
        let kept = old
            .iter_mut()
            .find(|row| row.as_ref().is_some_and(|row| row.key == key))
            .and_then(Option::take);
        if let Some(kept) = kept {
            if let Some(item) = kept.item {
                updates.push((item, value));
            }
            rows.push(kept);
            continue;
        }
        // A new row is built in a fragment of its own and moved into place below.
        let fragment = DocumentFragment::new().map_err(|_| Mismatch("cannot create nodes"))?;
        let item = marker("[")?;
        let close = marker("]")?;
        for node in [&item, &close] {
            fragment
                .append_child(node)
                .map_err(|_| Mismatch("cannot create nodes"))?;
        }
        let (scope, signal) = row(view, value, &item, true, list)?;
        rows.push(Row {
            key,
            open: item,
            close,
            scope,
            item: signal,
        });
    }
    for gone in old.into_iter().flatten() {
        for_range(&gone.open, &gone.close, remove)?;
        gone.scope.dispose();
    }
    // Rows already in order stay where they are; the others move before the first one that is
    // not, so appending or removing rows moves nothing else.
    let parent = open.parent_node().ok_or(Mismatch("a list has no parent"))?;
    let mut at = open.next_sibling();
    for row in &rows {
        if at
            .as_ref()
            .is_some_and(|node| node.is_same_node(Some(&row.open)))
        {
            at = row.close.next_sibling();
            continue;
        }
        for_range(&row.open, &row.close, |node| {
            parent
                .insert_before(node, at.as_ref())
                .map(drop)
                .map_err(|_| Mismatch("cannot move nodes"))
        })?;
    }
    for (item, value) in updates {
        item.set(value);
    }
    Ok(rows)
}

/// Call `f` on every node from `first` to `last`, both included, in order.
fn for_range(first: &Node, last: &Node, mut f: impl FnMut(&Node) -> Result<()>) -> Result<()> {
    let mut node = Some(first.clone());
    while let Some(current) = node {
        let next = current.next_sibling();
        let done = current.is_same_node(Some(last));
        f(&current)?;
        if done {
            break;
        }
        node = next;
    }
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

/// A value that never changes: already in the server's HTML, set once on a created element
/// (whose markup leaves out every attribute written with braces).
fn static_attribute<T: AttributeValue + 'static>(
    name: &'static str,
    value: impl FnOnce() -> T,
) -> AttributePart {
    if !creating() {
        return AttributePart::NONE;
    }
    let value = value();
    AttributePart(Some(Box::new(move |element: &Element| {
        value.apply(element, name);
    })))
}

macro_rules! static_attribute {
    ($($t:ty),* $(,)?) => {$(
        impl HydrateAttribute for $t {
            fn prepare(self, name: &'static str) -> AttributePart {
                static_attribute(name, || self.to_string())
            }
        }
        impl HydrateAttribute for &$t {
            fn prepare(self, name: &'static str) -> AttributePart {
                static_attribute(name, || self.to_string())
            }
        }
        impl HydrateAttribute for Option<$t> {
            fn prepare(self, name: &'static str) -> AttributePart {
                static_attribute(name, || self.map(|value| value.to_string()))
            }
        }
    )*};
}

static_attribute!(
    String,
    char,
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

impl HydrateAttribute for bool {
    fn prepare(self, name: &'static str) -> AttributePart {
        static_attribute(name, || self)
    }
}

impl HydrateAttribute for &bool {
    fn prepare(self, name: &'static str) -> AttributePart {
        static_attribute(name, || *self)
    }
}

impl HydrateAttribute for Option<bool> {
    fn prepare(self, name: &'static str) -> AttributePart {
        static_attribute(name, || self)
    }
}

impl HydrateAttribute for &str {
    fn prepare(self, name: &'static str) -> AttributePart {
        static_attribute(name, || self.to_owned())
    }
}

impl HydrateAttribute for Option<&str> {
    fn prepare(self, name: &'static str) -> AttributePart {
        static_attribute(name, || self.map(str::to_owned))
    }
}

/// Spread attributes, `<div {..attributes}>`: in the server's HTML already, and copied onto a
/// created element.
pub fn spread<S: coldforge_view::SpreadAttributes + ?Sized>(attributes: &S) -> AttributePart {
    if !creating() {
        return AttributePart::NONE;
    }
    let mut out = coldforge_view::HtmlWriter::new();
    attributes.render_attributes(&mut out);
    let html = ["<i", &out.finish().into_html(), "></i>"].concat();
    AttributePart(Some(Box::new(move |element: &Element| {
        let Some(source) = parse(&html)
            .ok()
            .and_then(|fragment| fragment.first_child())
            .and_then(|node| node.dyn_into::<Element>().ok())
        else {
            return;
        };
        for name in source.get_attribute_names().iter() {
            if let Some(name) = name.as_string()
                && let Some(value) = source.get_attribute(&name)
            {
                let _ = element.set_attribute(&name, &value);
            }
        }
    })))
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
/// removes it (and empties `value`, or unsets `checked` and `selected`), anything else sets it
/// as text.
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
                // The page shows the property, not the attribute: clear it too, or a value set
                // or typed earlier would stay in the field.
                if is_property(name) {
                    let cleared = if name == "value" {
                        JsValue::from_str("")
                    } else {
                        JsValue::FALSE
                    };
                    set(element, name, &cleared, None);
                }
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

/// Attach `handler` to the `event` of `element`.
///
/// Inside a part that changes shape, or an [`each`](crate::each) row, the listener is removed
/// when that part is replaced or the row goes, and with the island when a page swap removes
/// it. Outside any island it lives as long as the page.
pub fn on(element: &Element, event: &str, handler: impl FnMut(Event) + 'static) {
    let closure = Closure::<dyn FnMut(Event)>::new(handler);
    let _ = element.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
    if has_owner() {
        let element = element.clone();
        let event = event.to_owned();
        on_cleanup(move || {
            let _ = element
                .remove_event_listener_with_callback(&event, closure.as_ref().unchecked_ref());
        });
    } else {
        closure.forget();
    }
}

/// The browser side of `#[island]`: run the island's body, and hydrate its `<cf-island>`
/// element with what it returns.
pub fn island<P>(props: P, body: impl FnOnce(P) -> View) -> View {
    let inner = body(props);
    // An island created inside another island's changing part has no `<cf-island>` around it:
    // the server never rendered it.
    if creating() {
        return inner;
    }
    View::new("", move |at| {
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
///
/// The island runs in a scope of its own. The returned function disposes it: its effects,
/// listeners and [`on_cleanup`] callbacks go. The islands script calls it when a page swap
/// removes the island. Returns `undefined` when the island did not start.
pub fn mount<P: DeserializeOwned>(element: Element, name: &str, island: fn(P) -> View) -> JsValue {
    let json = element.get_attribute("data-props").unwrap_or_default();
    let props = match crate::json::from_str(&json) {
        Ok(props) => props,
        Err(error) => {
            unreadable(name, &error);
            return JsValue::UNDEFINED;
        }
    };
    let (hydrated, owner) = scope(|| island(props).hydrate(Some(element.into())));
    if let Err(Mismatch(problem)) = hydrated {
        owner.dispose();
        mismatch(name, problem);
        return JsValue::UNDEFINED;
    }
    Closure::once_into_js(move || owner.dispose())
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
