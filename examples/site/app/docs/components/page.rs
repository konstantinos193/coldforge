use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;

pub fn metadata() -> Metadata {
    Metadata::new().title("Components · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("markup", "Markup with view!"),
    ("components", "Components and props"),
    ("children", "Children"),
    ("attributes", "Attribute collections"),
    ("components-folder", "The _components folder"),
];

const VIEW: &str = r#"view! {
    <p class="count">{rooms.len()} " rooms"</p>
    <ul>
        {rooms.iter().map(|room| view! {
            <li><a href={Route::RoomsId { id: room.id }}>{&room.name}</a></li>
        }).collect::<Vec<_>>()}
    </ul>
    {error.map(|error| view! { <p class="error">{error}</p> })}
}"#;

const COMPONENT: &str = r#"#[component]
pub fn Badge(label: String, #[prop(default = 1)] count: u32) -> View {
    view! { <span class="badge">{label} ": " {count}</span> }
}

// Elsewhere:
view! {
    <Badge label="Rooms" />
    <Badge label="Guests" count={4} />
}"#;

const CHILDREN: &str = r#"#[component]
pub fn Card(title: String, children: View) -> View {
    view! {
        <article class="card">
            <h3>{title}</h3>
            {children}
        </article>
    }
}"#;

const ATTRIBUTES: &str = r#"let attributes = Attributes::new()
    .set("class", "book")
    .set("disabled", false);

view! { <button {..attributes}>"Book"</button> }"#;

const FOLDER: &[TreeRow] = &[
    (0, "app", true, false),
    (1, "_components", true, false),
    (2, "badge.rs", false, true),
    (1, "rooms", true, false),
    (2, "_components", true, false),
    (3, "card.rs", false, true),
    (2, "page.rs", false, false),
];

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Components" toc={TOC}
            prev={Some((Route::DocsRouteHandlers, "Route handlers"))}
            next={Some((Route::DocsStreaming, "Streaming and loading"))}>
            <p class="lede">
                "Markup is written with the " <code>"view!"</code> " macro and checked by the "
                "compiler. Components are plain functions with typed props."
            </p>

            <h2 id="markup">"Markup with view!"</h2>
            <p>
                "Text goes in string literals. Braces hold any Rust expression that renders: "
                "strings, numbers, other views, an Option of a view, or a Vec of views. "
                "Everything is escaped unless it goes through " <code>"Html::trusted"</code> "."
            </p>
            <Code code={VIEW} />
            <p>
                "Boolean attributes are added for " <code>"true"</code> " and left out for "
                <code>"false"</code> ". Static markup is escaped and merged at compile time."
            </p>

            <h2 id="components">"Components and props"</h2>
            <p>
                "A component is a function marked " <code>"#[component]"</code> ". Its arguments "
                "are its props. Props are required unless marked " <code>"#[prop(optional)]"</code>
                ", which uses Default, or " <code>"#[prop(default = expression)]"</code> "."
            </p>
            <Code file="app/_components/badge.rs" code={COMPONENT} />
            <p>
                "A missing, unknown or wrongly typed prop fails to compile. A full props value "
                "can be spread with " <code>"<Badge {..props} count={3} />"</code>
                ", and explicit props override the spread."
            </p>

            <h2 id="children">"Children"</h2>
            <p>"A prop named children receives the markup between the opening and closing tags."</p>
            <Code code={CHILDREN} />

            <h2 id="attributes">"Attribute collections"</h2>
            <p>
                "HTML elements accept a spread of attributes: an Attributes value, a list of name "
                "and value pairs, or a BTreeMap. Malformed names cannot inject attributes."
            </p>
            <Code code={ATTRIBUTES} />

            <h2 id="components-folder">"The _components folder"</h2>
            <p>
                "Files inside a _components folder are declared as modules automatically, "
                "following the folder hierarchy. No " <code>"mod"</code> " lines needed."
            </p>
            <FileTree rows={FOLDER} />
            <ul>
                <li><code>"use crate::_components::badge::*;"</code></li>
                <li><code>"use crate::_components::rooms::card::*;"</code></li>
            </ul>
            <p>"The glob import brings in the component and its generated props type."</p>
        </DocPage>
    }
}
