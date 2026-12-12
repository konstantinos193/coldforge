#![allow(missing_docs, clippy::unwrap_used)]

use coldforge::prelude::*;

#[component]
fn Card(title: String, #[prop(default = 2)] count: u32, #[prop(optional)] children: View) -> View {
    view! { <section><h2>{title}</h2><b>{count}</b>{children}</section> }
}

#[component]
fn Generic<'a, T: Render>(value: T, #[prop(default = "fallback")] label: &'a str) -> View {
    view! { <p>{label} {value}</p> }
}

#[action]
fn save() {}

// Not an app: pretend the router mounted it.
impl coldforge::__private::Mounted for save {}

#[test]
fn optional_props_have_defaults_and_explicit_values_override_them() {
    assert_eq!(
        view! { <Card title="Hello" /> }.into_html(),
        "<section><h2>Hello</h2><b>2</b></section>"
    );
    assert_eq!(
        view! { <Card title="Hello" count={5}>"Child"</Card> }.into_html(),
        "<section><h2>Hello</h2><b>5</b>Child</section>"
    );
    assert_eq!(
        view! { <Generic value={42} /> }.into_html(),
        "<p>fallback42</p>"
    );
}

#[test]
fn props_spread_preserves_required_values_and_allows_overrides() {
    let props = CardProps {
        title: "Base".to_owned(),
        count: 3,
        children: View::empty(),
    };
    assert_eq!(
        view! { <Card {..props} count={7} /> }.into_html(),
        "<section><h2>Base</h2><b>7</b></section>"
    );
}

#[test]
fn element_spreads_escape_values_and_support_boolean_attributes() {
    let attributes = Attributes::new()
        .set("class", "a\"b")
        .set("disabled", true)
        .set("hidden", false);
    assert_eq!(
        view! { <button {..attributes}>"Go"</button> }.into_html(),
        "<button class=\"a&quot;b\" disabled>Go</button>"
    );
    let pairs = [("title", "<unsafe>"), ("id", "x")];
    assert_eq!(
        view! { <div {..pairs} /> }.into_html(),
        "<div title=\"&lt;unsafe&gt;\" id=\"x\"></div>"
    );
}

#[test]
fn action_forms_accept_class_id_and_additional_attributes_without_protocol_overrides() {
    let attributes = Attributes::new()
        .set("action", "/evil")
        .set("method", "get")
        .set("data-test", "form");
    let html = view! { <ActionForm action={save} attributes={attributes} class="booking" id="book">"Submit"</ActionForm> }.into_html();
    assert!(html.starts_with("<form method=\"post\" action=\"/_cf/action/"));
    assert!(html.contains(" class=\"booking\""));
    assert!(html.contains(" id=\"book\""));
    assert!(html.contains(" data-test=\"form\""));
    assert!(!html.contains("/evil"));
    assert!(!html.contains("method=\"get\""));
}
