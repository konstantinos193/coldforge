//! Signals and memos in server-rendered markup: they render their current value.

use std::fmt::Display;

use coldforge_view::{AttributeValue, HtmlWriter, Render};

use crate::{Memo, Signal};

impl<T: Display + 'static> Render for Signal<T> {
    fn render(&self, out: &mut HtmlWriter) {
        self.with(|value| out.display(value));
    }
}

impl<T: Display + 'static> Render for Memo<T> {
    fn render(&self, out: &mut HtmlWriter) {
        self.with(|value| out.display(value));
    }
}

impl<T: AttributeValue + 'static> AttributeValue for Signal<T> {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        self.with(|value| value.render_attribute(name, out));
    }
}

impl<T: AttributeValue + 'static> AttributeValue for Memo<T> {
    fn render_attribute(&self, name: &str, out: &mut HtmlWriter) {
        self.with(|value| value.render_attribute(name, out));
    }
}

#[cfg(test)]
mod tests {
    use crate::{memo, signal};
    use coldforge_view::{AttributeValue, HtmlWriter, Render};

    #[test]
    fn signals_render_their_value_escaped() {
        let name = signal(String::from("<b>"));
        let len = memo(move || name.with(String::len));
        let mut out = HtmlWriter::new();
        name.render(&mut out);
        len.render(&mut out);
        signal(true).render_attribute("disabled", &mut out);
        signal(false).render_attribute("hidden", &mut out);
        assert_eq!(out.finish().into_html(), "&lt;b&gt;3 disabled");
    }
}
