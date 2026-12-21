use std::collections::BTreeMap;

use crate::{HtmlWriter, Render, View};

#[doc = "Head values merged from outer layouts to the page. A child replaces the same key."]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct Metadata {
    title: Option<String>,
    canonical: Option<String>,
    meta: BTreeMap<String, String>,
    open_graph: BTreeMap<String, String>,
    stylesheets: Vec<String>,
    scripts: Vec<String>,
}

impl Metadata {
    #[doc = "Empty metadata, inheriting every parent value."]
    pub fn new() -> Self {
        Self::default()
    }

    #[doc = "Set the document title."]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    #[doc = "Set the description meta tag."]
    pub fn description(self, description: impl Into<String>) -> Self {
        self.meta("description", description)
    }

    #[doc = "Set the canonical URL. Only HTTP(S) or local absolute paths are rendered."]
    pub fn canonical(mut self, url: impl Into<String>) -> Self {
        self.canonical = Some(url.into());
        self
    }

    #[doc = "Set a named meta tag, replacing an inherited tag with the same name."]
    pub fn meta(mut self, name: impl Into<String>, content: impl Into<String>) -> Self {
        self.meta.insert(name.into(), content.into());
        self
    }

    #[doc = "Set an Open Graph property, without the og: prefix."]
    pub fn open_graph(mut self, property: impl Into<String>, content: impl Into<String>) -> Self {
        self.open_graph.insert(property.into(), content.into());
        self
    }

    /// Link a stylesheet. Unlike the other values, stylesheets add up: a page keeps its layouts'
    /// stylesheets and adds its own after them. Only HTTP(S) URLs and local absolute paths render,
    /// each once.
    ///
    /// The app's own `styles/` folder is linked on every page without this.
    pub fn stylesheet(mut self, href: impl Into<String>) -> Self {
        self.stylesheets.push(href.into());
        self
    }

    /// Load a JavaScript module (`<script type="module">`). Like stylesheets, scripts add up
    /// and render once each. Coldforge uses it for the islands script.
    #[doc(hidden)]
    pub fn module_script(mut self, src: impl Into<String>) -> Self {
        self.scripts.push(src.into());
        self
    }

    #[doc = "Merge child values into this parent's metadata."]
    pub fn merge(mut self, child: Self) -> Self {
        let Self {
            title,
            canonical,
            meta,
            open_graph,
            stylesheets,
            scripts,
        } = child;
        self.title = title.or(self.title);
        self.canonical = canonical.or(self.canonical);
        self.meta.extend(meta);
        self.open_graph.extend(open_graph);
        self.stylesheets.extend(stylesheets);
        self.scripts.extend(scripts);
        self
    }

    #[doc = "Render escaped head markup."]
    pub fn into_view(self) -> View {
        let Self {
            title,
            canonical,
            meta,
            open_graph,
            stylesheets,
            scripts,
        } = self;
        let mut out = HtmlWriter::new();
        if let Some(title) = title {
            out.raw("<title>");
            out.text(&title);
            out.raw("</title>");
        }
        if let Some(url) = canonical.filter(|url| safe_url(url)) {
            out.raw("<link rel=\"canonical\"");
            out.attribute("href", &url);
            out.raw(">");
        }
        for (name, content) in meta {
            out.raw("<meta");
            out.attribute("name", &name);
            out.attribute("content", &content);
            out.raw(">");
        }
        for (property, content) in open_graph {
            out.raw("<meta");
            out.attribute("property", &format!("og:{property}"));
            out.attribute("content", &content);
            out.raw(">");
        }
        let mut linked: Vec<&str> = Vec::new();
        for href in &stylesheets {
            if !safe_url(href) || linked.contains(&href.as_str()) {
                continue;
            }
            linked.push(href);
            out.raw("<link rel=\"stylesheet\"");
            out.attribute("href", href);
            out.raw(">");
        }
        let mut loaded: Vec<&str> = Vec::new();
        for src in &scripts {
            if !safe_url(src) || loaded.contains(&src.as_str()) {
                continue;
            }
            loaded.push(src);
            out.raw("<script type=\"module\"");
            out.attribute("src", src);
            out.raw("></script>");
        }
        out.finish()
    }
}

fn safe_url(url: &str) -> bool {
    !url.chars().any(|c| c.is_control() || c == '\\')
        && ((url.starts_with('/') && !url.starts_with("//"))
            || url.starts_with("https://")
            || url.starts_with("http://"))
}

#[doc = "A placeholder for the merged metadata. Put `<Head />` inside the root layout's head."]
#[allow(non_snake_case)]
pub fn Head(_: HeadProps) -> View {
    let mut out = HtmlWriter::new();
    out.head();
    out.finish()
}

#[doc = "Props for Head."]
#[non_exhaustive]
pub struct HeadProps {}

impl HeadProps {
    #[doc(hidden)]
    pub fn __cf_builder() -> Self {
        Self {}
    }

    #[doc(hidden)]
    pub fn __cf_builder_from(self) -> Self {
        self
    }

    #[doc(hidden)]
    pub fn __cf_build(self) -> Self {
        self
    }
}

impl Render for Metadata {
    fn render(&self, out: &mut HtmlWriter) {
        out.view(self.clone().into_view());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn children_override_keys_and_inherit_the_rest() {
        let head = Metadata::new()
            .title("Parent")
            .description("Inherited")
            .open_graph("type", "website")
            .open_graph("title", "Parent")
            .merge(
                Metadata::new()
                    .title("Child <&>")
                    .open_graph("title", "Child"),
            )
            .into_view()
            .into_html();
        assert!(head.contains("<title>Child &lt;&amp;&gt;</title>"));
        assert!(head.contains("name=\"description\" content=\"Inherited\""));
        assert!(head.contains("property=\"og:type\" content=\"website\""));
        assert!(!head.contains("Parent"));
        assert_eq!(head.matches("og:title").count(), 1);
    }

    #[test]
    fn stylesheets_add_up_parents_first_once_each() {
        let html = Metadata::new()
            .stylesheet("/_cf/styles.abc.css")
            .merge(
                Metadata::new()
                    .stylesheet("/rooms.css?a=1&b=2")
                    .stylesheet("/_cf/styles.abc.css")
                    .stylesheet("javascript:alert(1)"),
            )
            .into_view()
            .into_html();
        assert_eq!(
            html,
            r#"<link rel="stylesheet" href="/_cf/styles.abc.css"><link rel="stylesheet" href="/rooms.css?a=1&amp;b=2">"#
        );
    }

    #[test]
    fn module_scripts_render_once_after_stylesheets() {
        let html = Metadata::new()
            .module_script("/_cf/islands.abc.js")
            .stylesheet("/a.css")
            .merge(
                Metadata::new()
                    .module_script("/_cf/islands.abc.js")
                    .module_script("javascript:alert(1)"),
            )
            .into_view()
            .into_html();
        assert_eq!(
            html,
            r#"<link rel="stylesheet" href="/a.css"><script type="module" src="/_cf/islands.abc.js"></script>"#
        );
    }

    #[test]
    fn escapes_values_and_rejects_unsafe_canonicals() {
        let html = Metadata::new()
            .meta("\" onload=\"x", "<script>")
            .canonical("javascript:alert(1)")
            .into_view()
            .into_html();
        assert!(!html.contains("<script>"));
        assert!(!html.contains("canonical"));
        assert!(html.contains("&quot; onload=&quot;x"));
        for url in ["//evil.test", "/\\evil.test", "https://a\n.test"] {
            assert_eq!(Metadata::new().canonical(url).into_view().into_html(), "");
        }
    }
}
