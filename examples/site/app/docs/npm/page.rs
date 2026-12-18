use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;

pub fn metadata() -> Metadata {
    Metadata::new().title("npm components · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("setup", "Set up"),
    ("use", "Use a component"),
    ("src", "What src names"),
    ("props", "Props and events"),
    ("how", "How it is built"),
    ("deploy", "Deploying"),
];

const SETUP: &str = r#"npm install --save-exact preact
npm install --save-dev --save-exact esbuild
npm install --save-exact recharts react-is   # whatever your components use"#;

const COMPONENT: &str = r#"import { Bar, BarChart, XAxis, YAxis } from "recharts";

export default function Occupancy({ weeks, emit }) {
  return (
    <BarChart width={600} height={220} data={weeks}>
      <XAxis dataKey="week" />
      <YAxis unit="%" />
      <Bar dataKey="percent" onClick={(w) => emit("week", w)} />
    </BarChart>
  );
}"#;

const PAGE: &str = r#"#[derive(Serialize)]
struct Week {
    week: String,
    percent: u32,
}

#[page]
async fn page() -> View {
    let weeks: Vec<Week> = occupancy().await;
    view! {
        <JsIsland src="./js/Occupancy.jsx" props={Occupancy { weeks: &weeks }} load="visible">
            <table>
                {weeks.iter().map(|w| view! { <tr><td>{&w.week}</td><td>{w.percent} "%"</td></tr> }).collect::<Vec<_>>()}
            </table>
        </JsIsland>
    }
}"#;

const CONFIG: &str = r#"[js]
framework = "react"            # "preact" by default
esbuild = "tools/esbuild"      # by default: COLDFORGE_ESBUILD, node_modules, then PATH"#;

const DOCKER: &str = r#"FROM node:22-trixie-slim AS js
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci

FROM rust:1-trixie AS build
WORKDIR /src
COPY . .
COPY --from=js /src/node_modules node_modules
RUN cargo build --locked --release"#;

#[page]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="npm components" toc={TOC}
            prev={Some((Route::DocsSessions, "Sessions"))}
            next={Some((Route::DocsTesting, "Testing"))}>
            <p class="lede">
                "Some things are better taken from npm than written again: charts, rich text "
                "editors, date pickers. " <code>"<JsIsland>"</code> " mounts a React or Preact "
                "component in the browser, over HTML the server rendered. Node is needed to "
                "build only: the server is still one binary that never runs it."
            </p>

            <h2 id="setup">"Set up"</h2>
            <p>
                "Add a " <code>"package.json"</code> " next to " <code>"Cargo.toml"</code>
                " with Preact, esbuild and the packages your components use, at exact versions, "
                "and commit the lockfile. " <code>"coldforge new --js"</code> " writes one."
            </p>
            <Code code={SETUP} />

            <h2 id="use">"Use a component"</h2>
            <p>
                "Write the component in " <code>"js/"</code> ", or name an export of a package "
                "directly. React libraries work as they are: " <code>"react"</code> " is bundled "
                "as Preact's compatibility layer."
            </p>
            <Code file="js/Occupancy.jsx" code={COMPONENT} />
            <p>
                "What you put inside the tag is the fallback: the server renders it, readers "
                "without JavaScript and search engines see it, and the browser replaces it with "
                "the component."
            </p>
            <Code file="app/rooms/page.rs" code={PAGE} />
            <p>
                <code>"load"</code> " says when it mounts, as for Rust islands: "
                <code>"\"now\""</code> " (the default), " <code>"\"visible\""</code> ", "
                <code>"\"idle\""</code> " or " <code>"\"interaction\""</code> ". Pages without a "
                <code>"<JsIsland>"</code> " load no JavaScript for them."
            </p>

            <h2 id="src">"What src names"</h2>
            <ul>
                <li><code>"\"recharts\""</code> ": the package's default export."</li>
                <li><code>"\"recharts:LineChart\""</code> ": its export " <code>"LineChart"</code> ". Scoped packages and subpaths work: " <code>"\"@scope/pkg/sub:Name\""</code> "."</li>
                <li><code>"\"./js/Chart.jsx\""</code> " and " <code>"\"./js/Chart.jsx:Name\""</code> ": a file of the app's, from the folder of " <code>"Cargo.toml"</code> "."</li>
            </ul>
            <p>
                <code>"src"</code> " must be a string literal: the build finds the components by "
                "reading the source, and " <code>"view!"</code> " refuses anything else, or a value "
                "that names nothing it can bundle, when the page compiles."
            </p>

            <h2 id="props">"Props and events"</h2>
            <p>
                <code>"props"</code> " takes anything that implements " <code>"Serialize"</code>
                " and arrives as JSON: a struct's fields become the component's props, and any "
                "other value arrives as " <code>"value"</code> ". The component also gets "
                <code>"emit(name, detail)"</code> ", which dispatches a bubbling DOM event from the "
                "island for the rest of the page to hear. Inside an " <code>"<ActionForm>"</code>
                ", a component that renders named inputs (a date picker) posts them with the form."
            </p>

            <h2 id="how">"How it is built"</h2>
            <ul>
                <li>
                    <code>"coldforge::build()"</code> " finds every " <code>"<JsIsland>"</code>
                    " in " <code>"app/"</code> " and " <code>"src/"</code> ", writes a small loader, "
                    "and bundles it with esbuild. Each component is a chunk of its own and the "
                    "framework is fetched with the first one: the loader is about 1 KB gzipped, "
                    "Preact about 5 KB."
                </li>
                <li>
                    "Every file is named by its content hash, embedded in the binary and served "
                    "under " <code>"/_cf/js/"</code> " with a year-long immutable cache. Release "
                    "builds are minified."
                </li>
                <li>
                    "Editing a component, or " <code>"npm install"</code> ", rebuilds; "
                    <code>"coldforge dev"</code> " watches " <code>"js/"</code> " and the lockfile."
                </li>
                <li>
                    "Coldforge never downloads esbuild. " <code>"COLDFORGE_SKIP_JS=1"</code>
                    " builds without the bundle, and pages show their fallbacks."
                </li>
            </ul>
            <Code file="coldforge.toml" code={CONFIG} />

            <h2 id="deploy">"Deploying"</h2>
            <p>
                "Install the packages in a stage of their own and hand " <code>"node_modules"</code>
                " to the Rust build. The final image holds the binary alone."
            </p>
            <Code file="Dockerfile" code={DOCKER} />
        </DocPage>
    }
}
