use std::collections::BTreeMap;

use crate::{AttributeValue, HtmlWriter};

#[doc = "A collection of escaped HTML attributes for spreading into an element."]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct Attributes {
    values: BTreeMap<String, String>,
}

impl Attributes {
    #[doc = "An empty attribute collection."]
    pub fn new() -> Self {
        Self::default()
    }

    #[doc = "Set an attribute. Invalid names are ignored; values use the normal escaping rules."]
    pub fn set(mut self, name: impl Into<String>, value: impl AttributeValue) -> Self {
        let name = name.into();
        if valid_name(&name) {
            let mut out = HtmlWriter::new();
            value.render_attribute(&name, &mut out);
            self.values.insert(name, out.finish().into_html());
        }
        self
    }

    #[doc = "Remove an attribute, for components with reserved protocol attributes."]
    pub fn remove(mut self, name: &str) -> Self {
        self.values.retain(|key, _| !key.eq_ignore_ascii_case(name));
        self
    }
}

#[doc = "Render a collection of attributes in view! using <div {..attributes} />."]
pub trait SpreadAttributes {
    #[doc = "Append escaped attributes to the element's opening tag."]
    fn render_attributes(&self, out: &mut HtmlWriter);
}

impl SpreadAttributes for Attributes {
    fn render_attributes(&self, out: &mut HtmlWriter) {
        for value in self.values.values() {
            out.raw(value);
        }
    }
}

impl<T: SpreadAttributes + ?Sized> SpreadAttributes for &T {
    fn render_attributes(&self, out: &mut HtmlWriter) {
        (**self).render_attributes(out);
    }
}

impl<K: AsRef<str>, V: AttributeValue> SpreadAttributes for [(K, V)] {
    fn render_attributes(&self, out: &mut HtmlWriter) {
        for (name, value) in self {
            if valid_name(name.as_ref()) {
                value.render_attribute(name.as_ref(), out);
            }
        }
    }
}

impl<K: AsRef<str>, V: AttributeValue, const N: usize> SpreadAttributes for [(K, V); N] {
    fn render_attributes(&self, out: &mut HtmlWriter) {
        self.as_slice().render_attributes(out);
    }
}

impl<K: AsRef<str>, V: AttributeValue> SpreadAttributes for Vec<(K, V)> {
    fn render_attributes(&self, out: &mut HtmlWriter) {
        self.as_slice().render_attributes(out);
    }
}

impl<K: AsRef<str>, V: AttributeValue> SpreadAttributes for BTreeMap<K, V> {
    fn render_attributes(&self, out: &mut HtmlWriter) {
        for (name, value) in self {
            if valid_name(name.as_ref()) {
                value.render_attribute(name.as_ref(), out);
            }
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_names_cannot_inject_markup() {
        let attrs = Attributes::new()
            .set("class", "a\"b")
            .set("x\" onclick=\"evil", "x");
        let mut out = HtmlWriter::new();
        attrs.render_attributes(&mut out);
        assert_eq!(out.finish().into_html(), " class=\"a&quot;b\"");
    }
}
