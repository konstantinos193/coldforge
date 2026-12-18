//! Keyed lists: `{each(items, key, view)}` in `view!`.
//!
//! On the server it renders `view(item)` for every item, each in its own dynamic part. In the
//! browser it follows `items`: when the list changes, an item whose key was there before keeps
//! its DOM nodes, signals and state (moved into place if the order changed), a new key gets a
//! new view, and a key that is gone takes its nodes and signals with it.
//!
//! [`each`] hands each row its item once, when the row is built. [`each_item`] hands it a
//! signal instead, which a row that is kept gets the list's new item through, so an edited item
//! shows its new data without losing the row's DOM or state.

use coldforge_view::{HtmlWriter, Render};

use crate::{Signal, scope, signal};

/// A keyed list in `view!`, made with [`each`] or [`each_item`].
#[must_use]
pub struct Each<I, K, F> {
    pub(crate) items: I,
    /// Only the browser matches rows; the server renders them in order.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) key: K,
    pub(crate) view: F,
}

/// A list that follows `items`, showing `view(item)` for each one, matched across changes by
/// `key(&item)`.
///
/// ```ignore
/// let todos = signal(vec![Todo { id: 1, text: "Milk".into() }]);
/// view! {
///     <ul>{each(move || todos.get(), |todo| todo.id, |todo| view! { <li>{todo.text}</li> })}</ul>
/// }
/// ```
///
/// `items` is the only reactive part: reading signals in `view` while it builds an item does not
/// rebuild the list (use `{signal}` or `{move || ...}` inside the item's view for that). Keys
/// are compared with `==`, so a list of `n` items costs `n * n` comparisons when it changes:
/// fine for the lists an island shows, not for many thousands of rows.
///
/// A row that is kept keeps the view it was built with: replacing an item with an edited copy
/// under the same key does not change what the row shows. When items change in place, use
/// [`each_item`].
pub fn each<I, K, F, T, Key, V>(items: I, key: K, view: F) -> Each<I, K, ByValue<F>>
where
    I: Fn() -> Vec<T> + 'static,
    K: Fn(&T) -> Key + 'static,
    F: Fn(T) -> V + 'static,
    Key: PartialEq + 'static,
    T: 'static,
{
    Each {
        items,
        key,
        view: ByValue(view),
    }
}

/// Like [`each`], but `view` gets the item as a [`Signal`], which follows the list: when the list
/// changes and a row is kept, its signal is set to the item now under that key. Read it in the
/// row's reactive parts to show the current data, while the row keeps its nodes and state (a
/// ticked box, a field being typed in, signals of its own).
///
/// ```ignore
/// let todos = signal(vec![Todo { id: 1, text: "Milk".into() }]);
/// view! {
///     <ul>{each_item(move || todos.get(), |todo| todo.id, |todo| view! {
///         <li><input type="checkbox" /> {move || todo.with(|todo| todo.text.clone())}</li>
///     })}</ul>
/// }
/// // Renaming todo 1 changes its label; its box stays as it was.
/// todos.update(|list| list[0].text = "Oat milk".into());
/// ```
///
/// The signal belongs to the row: setting it yourself changes the row until the list next
/// changes.
pub fn each_item<I, K, F, T, Key, V>(items: I, key: K, view: F) -> Each<I, K, ByItem<F>>
where
    I: Fn() -> Vec<T> + 'static,
    K: Fn(&T) -> Key + 'static,
    F: Fn(Signal<T>) -> V + 'static,
    Key: PartialEq + 'static,
    T: 'static,
{
    Each {
        items,
        key,
        view: ByItem(view),
    }
}

/// How a row's view is built from its item: [`ByValue`] or [`ByItem`].
#[doc(hidden)]
pub trait ItemView<T> {
    /// The row's view.
    type View;
    /// Build the row for `value`, with the signal a kept row gets its new items through, if it
    /// takes them.
    fn build(&self, value: T) -> (Self::View, Option<Signal<T>>);
}

/// [`each`]'s rows: built once from the item.
#[doc(hidden)]
#[derive(Debug)]
pub struct ByValue<F>(F);

/// [`each_item`]'s rows: built from a signal that follows the item.
#[doc(hidden)]
#[derive(Debug)]
pub struct ByItem<F>(F);

impl<F: Fn(T) -> V, T, V> ItemView<T> for ByValue<F> {
    type View = V;
    fn build(&self, value: T) -> (V, Option<Signal<T>>) {
        ((self.0)(value), None)
    }
}

impl<F: Fn(Signal<T>) -> V, T: 'static, V> ItemView<T> for ByItem<F> {
    type View = V;
    fn build(&self, value: T) -> (V, Option<Signal<T>>) {
        let item = signal(value);
        ((self.0)(item), Some(item))
    }
}

impl<I, K, F> std::fmt::Debug for Each<I, K, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Each")
    }
}

impl<I, K, F, T> Render for Each<I, K, F>
where
    I: Fn() -> Vec<T>,
    F: ItemView<T>,
    F::View: Render,
{
    fn render(&self, out: &mut HtmlWriter) {
        // Each item is its own dynamic part inside the list's, as for a `Vec`, so the browser
        // can tell where one ends and the next begins. What a row creates to render (its item's
        // signal) goes once it is written.
        for item in (self.items)() {
            out.dynamic_start();
            let ((), row) = scope(|| self.view.build(item).0.render(out));
            row.dispose();
            out.dynamic_end();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_every_item_as_its_own_part_inside_an_island() {
        let list = each(
            || vec![(1, "a"), (2, "<b>")],
            |item| item.0,
            |item| String::from(item.1),
        );
        let mut out = HtmlWriter::new();
        list.render(&mut out);
        assert_eq!(
            out.finish().into_html(),
            "a&lt;b&gt;",
            "outside islands: no markers"
        );

        let _island = coldforge_view::enter_island();
        let mut out = HtmlWriter::new();
        list.render(&mut out);
        assert_eq!(
            out.finish().into_html(),
            "<!--[-->a<!--]--><!--[-->&lt;b&gt;<!--]-->"
        );
    }

    #[test]
    fn each_item_renders_the_same_rows_and_leaves_no_signals_behind() {
        let before = crate::live_nodes();
        let list = each_item(
            || vec![(1, "a"), (2, "<b>")],
            |item| item.0,
            |item: Signal<(i32, &str)>| item.with(|item| String::from(item.1)),
        );
        let _island = coldforge_view::enter_island();
        let mut out = HtmlWriter::new();
        list.render(&mut out);
        assert_eq!(
            out.finish().into_html(),
            "<!--[-->a<!--]--><!--[-->&lt;b&gt;<!--]-->"
        );
        assert_eq!(crate::live_nodes(), before);
    }
}
