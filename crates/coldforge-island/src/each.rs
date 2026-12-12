//! Keyed lists: `{each(items, key, view)}` in `view!`.
//!
//! On the server it renders `view(item)` for every item, each in its own dynamic part. In the
//! browser it follows `items`: when the list changes, an item whose key was there before keeps
//! its DOM nodes, signals and state (moved into place if the order changed), a new key gets a
//! new view, and a key that is gone takes its nodes and signals with it.

use coldforge_view::{HtmlWriter, Render};

/// A keyed list in `view!`, made with [`each`].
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
pub fn each<I, K, F, T, Key, V>(items: I, key: K, view: F) -> Each<I, K, F>
where
    I: Fn() -> Vec<T> + 'static,
    K: Fn(&T) -> Key + 'static,
    F: Fn(T) -> V + 'static,
    Key: PartialEq + 'static,
    T: 'static,
{
    Each { items, key, view }
}

impl<I, K, F> std::fmt::Debug for Each<I, K, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Each")
    }
}

impl<I, K, F, T, V> Render for Each<I, K, F>
where
    I: Fn() -> Vec<T>,
    F: Fn(T) -> V,
    V: Render,
{
    fn render(&self, out: &mut HtmlWriter) {
        // Each item is its own dynamic part inside the list's, as for a `Vec`, so the browser
        // can tell where one ends and the next begins.
        for item in (self.items)() {
            out.dynamic_start();
            (self.view)(item).render(out);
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
}
