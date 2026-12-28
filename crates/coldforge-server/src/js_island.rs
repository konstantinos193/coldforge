//! `<JsIsland>`: a component from npm, or from the app's own JavaScript, mounted in the browser.

use coldforge_view::{Attributes, HtmlWriter, SpreadAttributes, View};
use serde::Serialize;

/// When a [`JsIsland`] mounts, as its `load` prop says. Anything else is refused by `view!`.
const LOADS: [&str; 4] = ["now", "visible", "idle", "interaction"];

/// A JavaScript component (React or Preact) mounted in the browser, from npm or the app's own
/// files.
///
/// ```ignore
/// view! {
///     <JsIsland src="./js/Occupancy.jsx" props={occupancy} load="visible">
///         <p>"Occupancy: 72% this week."</p>
///     </JsIsland>
/// }
/// ```
///
/// `src` names the component, as a string literal the build can read:
///
/// | `src` | Component |
/// |---|---|
/// | `"package"` | the package's default export |
/// | `"package:Name"` | its export `Name` (`"@scope/package/sub:Name"` works too) |
/// | `"./js/Chart.jsx"` | the default export of a file, from the folder of `Cargo.toml` |
/// | `"./js/Chart.jsx:Name"` | that file's export `Name` |
///
/// At build time `coldforge::build()` finds every `JsIsland` in `app/` and `src/` and bundles
/// what they name with esbuild, from the app's `node_modules`: Node and npm are for the build
/// only, never in production. Each component is a chunk of its own, loaded only by pages that
/// show it, with the framework shared between them.
///
/// `props` is any `Serialize` value, sent to the browser as JSON: a struct or map gives its
/// fields as the component's props, and anything else arrives as the `value` prop. The
/// component also gets `emit(name, detail)`, which dispatches a bubbling `CustomEvent` from the
/// island's element, for the page's other scripts and islands to listen to. The name `emit` is
/// reserved: a prop of yours under it is dropped, with an error in the browser's console.
///
/// The server renders the tag's children (a fallback: a summary, a table, "Loading…") inside a
/// `<cf-js-island>` element, and the browser replaces them with the component. Readers without
/// JavaScript, and search engines, see the fallback. The element is `display: block`; wrap it to
/// lay it out some other way, and give it `class` or `id` to style it.
///
/// `load` says when it mounts, as for `#[island]`: `"now"` (the default), `"visible"` (within
/// 200 px of the viewport), `"idle"` or `"interaction"` (the first pointer, focus or touch).
/// Pages that render no `JsIsland` load no JavaScript for them.
#[allow(non_snake_case)]
#[must_use]
pub fn JsIsland<P: Serialize>(props: JsIslandProps<P>) -> View {
    let JsIslandProps {
        src,
        props,
        load,
        children,
        attributes,
    } = props;
    let json = match serde_json::to_string(&props) {
        Ok(json) => json,
        Err(error) => {
            // Props that cannot be serialized still show the fallback; the component never
            // mounts.
            tracing::warn!(%src, %error, "a JsIsland's props could not be serialized");
            return children;
        }
    };
    let mut out = HtmlWriter::new();
    out.js_islands();
    out.raw(r#"<cf-js-island style="display:block""#);
    out.attribute("data-cf-js", src);
    out.attribute("data-props", &json);
    if load != "now" && LOADS.contains(&load) {
        out.attribute("data-load", load);
    }
    attributes
        .remove("style")
        .remove("data-cf-js")
        .remove("data-props")
        .remove("data-load")
        .render_attributes(&mut out);
    out.raw(">");
    out.view(children);
    out.raw("</cf-js-island>");
    out.finish()
}

/// Props for [`JsIsland`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct JsIslandProps<P> {
    /// The component: `"package"`, `"package:Export"`, `"./file.jsx"` or `"./file.jsx:Export"`.
    pub src: &'static str,
    /// The component's props, sent as JSON.
    pub props: P,
    /// When it mounts: `"now"`, `"visible"`, `"idle"` or `"interaction"`.
    pub load: &'static str,
    /// What the server renders until the component mounts.
    pub children: View,
    /// Attributes for the `<cf-js-island>` element, such as `class`.
    pub attributes: Attributes,
}

#[doc = "Builds [`JsIslandProps`]; `view!` calls it."]
#[must_use]
pub struct JsIslandPropsBuilder<P> {
    props: JsIslandProps<P>,
}

impl JsIslandProps<()> {
    #[doc(hidden)]
    pub fn __cf_builder() -> JsIslandPropsBuilder<()> {
        JsIslandPropsBuilder {
            props: JsIslandProps {
                src: "",
                props: (),
                load: "now",
                children: View::empty(),
                attributes: Attributes::new(),
            },
        }
    }
}

impl<P> JsIslandProps<P> {
    #[doc(hidden)]
    pub fn __cf_builder_from(self) -> JsIslandPropsBuilder<P> {
        JsIslandPropsBuilder { props: self }
    }
}

impl<P> JsIslandPropsBuilder<P> {
    #[doc = "Set the component, as a string literal."]
    pub fn src(mut self, src: &'static str) -> Self {
        self.props.src = src;
        self
    }

    #[doc = "Set the component's props."]
    pub fn props<Q: Serialize>(self, props: Q) -> JsIslandPropsBuilder<Q> {
        let JsIslandProps {
            src,
            props: _,
            load,
            children,
            attributes,
        } = self.props;
        JsIslandPropsBuilder {
            props: JsIslandProps {
                src,
                props,
                load,
                children,
                attributes,
            },
        }
    }

    #[doc = "Set when the component mounts."]
    pub fn load(mut self, load: &'static str) -> Self {
        self.props.load = load;
        self
    }

    #[doc = "Set what shows until the component mounts."]
    pub fn children(mut self, children: View) -> Self {
        self.props.children = children;
        self
    }

    #[doc = "Set the element's CSS class."]
    pub fn class(mut self, class: String) -> Self {
        self.props.attributes = self.props.attributes.set("class", class);
        self
    }

    #[doc = "Set the element's ID."]
    pub fn id(mut self, id: String) -> Self {
        self.props.attributes = self.props.attributes.set("id", id);
        self
    }

    #[doc = "Set more attributes for the element."]
    pub fn attributes(mut self, attributes: Attributes) -> Self {
        self.props.attributes = attributes;
        self
    }
}

impl<P: Serialize> JsIslandPropsBuilder<P> {
    #[doc(hidden)]
    pub fn __cf_build(self) -> JsIslandProps<P> {
        self.props
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[derive(Serialize)]
    struct Day {
        day: &'static str,
        booked: u32,
    }

    #[test]
    fn renders_the_fallback_inside_an_element_naming_the_component() {
        let view = JsIsland(
            JsIslandProps::__cf_builder()
                .src("./js/Chart.jsx:Occupancy")
                .props(vec![Day {
                    day: "Mon",
                    booked: 3,
                }])
                .load("visible")
                .class("chart".to_owned())
                .children(View::text("3 rooms booked on Monday"))
                .__cf_build(),
        );
        assert!(view.has_js_islands());
        assert!(!view.has_islands());
        assert_eq!(
            view.into_html(),
            "<cf-js-island style=\"display:block\" data-cf-js=\"./js/Chart.jsx:Occupancy\" \
             data-props=\"[{&quot;day&quot;:&quot;Mon&quot;,&quot;booked&quot;:3}]\" \
             data-load=\"visible\" class=\"chart\">3 rooms booked on Monday</cf-js-island>"
        );
    }

    #[test]
    fn props_cannot_close_the_attribute_or_the_element() {
        let html = JsIsland(
            JsIslandProps::__cf_builder()
                .src("x")
                .props(BTreeMap::from([("name", "\"><script>alert(1)</script>")]))
                .__cf_build(),
        )
        .into_html();
        assert!(!html.contains("<script>"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
        // No props is `null`, and loading now writes no attribute.
        let html = JsIsland(JsIslandProps::__cf_builder().src("x").__cf_build()).into_html();
        assert_eq!(
            html,
            r#"<cf-js-island style="display:block" data-cf-js="x" data-props="null"></cf-js-island>"#
        );
    }

    #[test]
    fn attributes_cannot_replace_what_the_loader_reads() {
        let html = JsIsland(
            JsIslandProps::__cf_builder()
                .src("chart")
                .attributes(
                    Attributes::new()
                        .set("data-cf-js", "other")
                        .set("data-props", "{}")
                        .set("data-load", "never")
                        .set("style", "display:none")
                        .set("title", "Occupancy"),
                )
                .__cf_build(),
        )
        .into_html();
        assert_eq!(
            html,
            r#"<cf-js-island style="display:block" data-cf-js="chart" data-props="null" title="Occupancy"></cf-js-island>"#
        );
    }

    #[test]
    fn props_that_cannot_be_serialized_leave_the_fallback() {
        // JSON object keys must be strings.
        let props = BTreeMap::from([((1, 2), "x")]);
        let view = JsIsland(
            JsIslandProps::__cf_builder()
                .src("chart")
                .props(props)
                .children(View::text("fallback"))
                .__cf_build(),
        );
        assert!(!view.has_js_islands());
        assert_eq!(view.into_html(), "fallback");
    }

    #[test]
    fn an_unknown_load_mounts_now() {
        let html = JsIsland(
            JsIslandProps::__cf_builder()
                .src("x")
                .load("someday")
                .__cf_build(),
        )
        .into_html();
        assert!(!html.contains("data-load"), "{html}");
    }
}
