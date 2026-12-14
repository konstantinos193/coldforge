//! `view!`, `#[component]` and rendering, end to end.

use coldforge::prelude::*;

fn html(view: View) -> String {
    view.into_html()
}

#[test]
fn static_markup_and_text() {
    let view = view! { <p class="lead">"Hello & <welcome>"</p> };
    assert_eq!(
        html(view),
        r#"<p class="lead">Hello &amp; &lt;welcome&gt;</p>"#
    );
}

#[test]
fn doctype_fragments_and_comments() {
    let view = view! {
        <!DOCTYPE html>
        <>
            <!-- "not rendered" -->
            <b>"a"</b>
            <i>"b"</i>
        </>
    };
    assert_eq!(html(view), "<!DOCTYPE html><b>a</b><i>b</i>");
}

#[test]
fn expressions_are_escaped() {
    let name = "<script>alert(1)</script>";
    let count = 3_u32;
    let view = view! { <p>{name} " x" {count}</p> };
    assert_eq!(
        html(view),
        "<p>&lt;script&gt;alert(1)&lt;/script&gt; x3</p>"
    );
}

#[test]
fn trusted_html_is_not_escaped() {
    let view = view! { <div>{Html::trusted("<b>bold</b>")}</div> };
    assert_eq!(html(view), "<div><b>bold</b></div>");
}

#[test]
fn field_access_borrows() {
    struct Room {
        name: String,
    }
    let room = Room {
        name: "Loft".to_owned(),
    };
    let view = view! { <h1>{room.name}</h1> };
    // `room` is still usable: the macro borrowed `room.name` instead of moving it.
    assert_eq!(room.name, "Loft");
    assert_eq!(html(view), "<h1>Loft</h1>");
}

#[test]
fn attributes() {
    let href = "/a?b=1&c=\"2\"";
    let view = view! {
        <a href={href} data-id=7 hidden={false} download={true} title={None::<&str>}>"x"</a>
    };
    assert_eq!(
        html(view),
        r#"<a href="/a?b=1&amp;c=&quot;2&quot;" data-id="7" download>x</a>"#
    );
}

#[test]
fn bare_attribute_and_static_escaping() {
    let view = view! { <input type="text" value="say \"hi\"" required /> };
    assert_eq!(
        html(view),
        r#"<input type="text" value="say &quot;hi&quot;" required>"#
    );
}

#[test]
fn void_elements_have_no_closing_tag() {
    let view = view! { <br /><img src="a.png" alt="" /><div /> };
    assert_eq!(html(view), r#"<br><img src="a.png" alt=""><div></div>"#);
}

#[test]
fn script_and_style_text_is_raw() {
    let view = view! { <script>"if (a < b && c) {}"</script><style>"a > b { }"</style> };
    assert_eq!(
        html(view),
        "<script>if (a < b && c) {}</script><style>a > b { }</style>"
    );
}

#[test]
fn loops_and_conditionals_are_plain_rust() {
    let items = ["one", "two"];
    let logged_in = false;
    let view = view! {
        <ul>{items.iter().map(|item| view! { <li>{*item}</li> }).collect::<Vec<_>>()}</ul>
        {logged_in.then(|| view! { <p>"Welcome back"</p> })}
        {if items.len() < usize::from(logged_in) { view! { <p>"Empty"</p> } } else { view! { <p>"Full"</p> } }}
    };
    assert_eq!(html(view), "<ul><li>one</li><li>two</li></ul><p>Full</p>");
}

#[component]
fn Badge(label: String, count: u32) -> View {
    view! { <span class="badge">{label} ": " {count}</span> }
}

#[component]
fn Panel(title: &'static str, children: View) -> View {
    view! { <section><h2>{title}</h2>{children}</section> }
}

#[test]
fn components_take_props_and_children() {
    let n = 5;
    let view = view! {
        <Panel title="Stats">
            <Badge label="rooms" count={n} />
            <p>"done"</p>
        </Panel>
    };
    assert_eq!(
        html(view),
        r#"<section><h2>Stats</h2><span class="badge">rooms: 5</span><p>done</p></section>"#
    );
}

#[test]
fn views_nest_and_keep_slots() {
    let inner = view! { <em>"inner"</em> };
    let outer = view! { <div>{inner} {Children}</div> };
    assert!(outer.has_slot());
    let filled = outer.fill_slot(view! { "page" });
    assert_eq!(html(filled), "<div><em>inner</em>page</div>");
}

/// Issue #57: the browser adds a `<tbody>` around rows written straight inside a table, so the
/// server writes it, and the HTML says what the DOM will hold.
#[test]
fn rows_straight_in_a_table_are_written_in_a_tbody() {
    let count = 3;
    let view = view! {
        <table>
            <thead><tr><th>"n"</th></tr></thead>
            <tr><td>{count}</td></tr>
            <tr><td>"b"</td></tr>
        </table>
    };
    assert_eq!(
        html(view),
        "<table><thead><tr><th>n</th></tr></thead><tbody><tr><td>3</td></tr><tr><td>b</td></tr></tbody></table>"
    );
    let explicit = view! { <table><tbody><tr><td>"a"</td></tr></tbody></table> };
    assert_eq!(
        html(explicit),
        "<table><tbody><tr><td>a</td></tr></tbody></table>"
    );
}

/// Issue #55: a textarea's value is its text, escaped, with nothing else in it.
#[test]
fn a_textarea_value_is_plain_escaped_text() {
    let draft = "Dear <team>,\n& more";
    let view = view! { <textarea name="draft">{draft}</textarea> };
    assert_eq!(
        html(view),
        "<textarea name=\"draft\">Dear &lt;team&gt;,\n&amp; more</textarea>"
    );
}
