//! Rendering an island on the server.

use coldforge_view::{HtmlWriter, View};
use serde::Serialize;

/// Render an island: its HTML, with hydration markers around every dynamic part, inside a
/// `<cf-island>` element naming it and carrying its props as JSON.
///
/// The signals the island creates are freed once it has rendered. `#[island]` calls this.
#[doc(hidden)]
pub fn render_island<P: Serialize>(name: &str, props: P, body: impl FnOnce(P) -> View) -> View {
    let json = serde_json::to_string(&props);
    let inner = {
        let _island = coldforge_view::enter_island();
        let (inner, scope) = crate::scope(|| body(props));
        scope.dispose();
        inner
    };
    let mut out = HtmlWriter::new();
    let Ok(json) = json else {
        // Props that cannot be serialized (a map with non-string keys, a failing `Serialize`)
        // still render, without the wrapper: the island stays static HTML.
        out.view(inner);
        return out.finish();
    };
    out.islands();
    // `display: contents` keeps the wrapper out of layout, so an island can be a flex or grid
    // item like the markup it contains.
    out.raw("<cf-island style=\"display:contents\"");
    out.attribute("data-cf", name);
    out.attribute("data-props", &json);
    out.raw(">");
    out.view(inner);
    out.raw("</cf-island>");
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal;
    use serde::Serialize;

    #[derive(Serialize)]
    struct Props {
        start: i32,
        label: String,
    }

    #[test]
    fn wraps_the_island_with_its_name_and_props_and_marks_dynamic_parts() {
        let before = crate::live_nodes();
        let view = render_island(
            "Counter",
            Props {
                start: 3,
                label: "a\"b".into(),
            },
            |props| {
                let count = signal(props.start);
                let mut out = HtmlWriter::new();
                out.raw("<p>");
                out.dynamic_start();
                coldforge_view::Render::render(&count, &mut out);
                out.dynamic_end();
                out.raw("</p>");
                out.finish()
            },
        );
        assert!(view.has_islands());
        assert_eq!(
            view.into_html(),
            "<cf-island style=\"display:contents\" data-cf=\"Counter\" \
             data-props=\"{&quot;start&quot;:3,&quot;label&quot;:&quot;a\\&quot;b&quot;}\">\
             <p><!--[-->3<!--]--></p></cf-island>"
        );
        assert_eq!(
            crate::live_nodes(),
            before,
            "the island's signals are freed"
        );
        assert!(!coldforge_view::rendering_island());
    }
}
