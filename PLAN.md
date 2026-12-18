# Coldforge: what we need to build

Date: 02/12/2026
Status: idea, nothing built yet

## 1. The pitch

File-based routing, one Rust binary, no Node in production, and React still usable where you need it.

Pages are "cold": rendered to HTML on the server, zero JavaScript by default. Only the parts marked as islands "heat up" in the browser. When the ecosystem has something Rust does not (charts, rich text editors, date pickers), you drop in an npm component as an island instead of rewriting it.

## 2. Principles

1. **Server first.** A page ships no WASM or JS unless it contains an island.
2. **The compiler checks the app.** Routes, links, action calls and props are typed. A typo in a URL does not compile.
3. **Conventions over configuration.** The `app/` folder is the router. No route table to maintain.
4. **No waterfalls.** Every layout and page in a route loads in parallel.
5. **One binary.** `coldforge build` produces a single executable with all assets embedded.
6. **Do not fight npm.** Rust everywhere by default, npm components as an escape hatch.
7. **Stand on existing crates.** Axum, Tower, Tokio, serde. Write only what is new.

## 3. What an app looks like

```
my-app/
  Cargo.toml
  build.rs                  # one line: coldforge::build()
  coldforge.toml            # optional config
  app/
    layout.rs               # root layout (html, head, body)
    page.rs                 # /
    not_found.rs
    middleware.rs           # runs before every request
    rooms/
      layout.rs
      page.rs               # /rooms
      [id]/
        page.rs             # /rooms/:id
        loading.rs          # shown while page streams
        error.rs            # shown if page returns Err
    (marketing)/            # group: no URL segment
      about/page.rs         # /about
    docs/[...slug]/page.rs  # catch-all
    api/health/route.rs     # plain handler, no HTML
    _components/            # private: never a route
  islands/                  # Rust islands (WASM)
  public/                   # served as-is
  styles/                   # global CSS
```

A page:

```rust
use coldforge::prelude::*;

#[page]
async fn page(Path(id): Path<u32>, db: State<Db>) -> Result<View> {
    let room = db.room(id).await?;
    Ok(view! {
        <h1>{room.name}</h1>
        <p>{room.description}</p>
        <BookButton room_id={room.id} />
        <JsIsland src="recharts:LineChart" props={room.occupancy} />
    })
}

pub fn metadata(room: &Room) -> Metadata {
    Metadata::title(format!("{} | Rooms", room.name))
}
```

An action:

```rust
#[action]
async fn book(form: Form<Booking>, user: Auth, db: State<Db>) -> Result<Redirect> {
    form.validate()?;
    let id = db.create_booking(&user, &form).await?;
    Ok(Redirect::to(Route::Booking { id }))
}
```

An island:

```rust
#[island]
fn BookButton(room_id: u32) -> View {
    let pending = signal(false);
    view! {
        <ActionForm action={book}>
            <input type="hidden" name="room_id" value={room_id} />
            <button disabled={pending}>"Book"</button>
        </ActionForm>
    }
}
```

## 4. Workspace layout

```
coldforge/
  crates/
    coldforge/            # facade crate, re-exports, prelude
    coldforge-router/     # scans app/, generates routes.rs (used from build.rs)
    coldforge-macros/     # #[page], #[layout], #[action], #[island], view!
    coldforge-view/       # View type, HTML rendering, escaping, streaming
    coldforge-server/     # Axum integration, request pipeline, actions endpoint
    coldforge-island/     # WASM runtime: signals, hydration, DOM patching
    coldforge-bridge/     # npm islands: bundling and mounting React components
    coldforge-cache/      # route and data cache, tags, revalidation
    coldforge-cli/        # coldforge new / dev / build / start
  examples/
    hello/
    rooms/                # realistic demo: list, detail, form, chart
  docs/
  PLAN.md
```

## 5. Components to build

### 5.1 Router codegen (`coldforge-router`)

What it does: walks `app/` at build time and writes `OUT_DIR/routes.rs`.

- Map folders to URL segments: static, `[param]`, `[...catch_all]`, `[[...optional]]`, `(group)`, `_private`.
- Pull in each file with `#[path = "app/rooms/[id]/page.rs"] mod ...` (brackets are fine in `#[path]`, not in module names).
- Generate a `Route` enum with one variant per page, fields for params, `Display` for the URL, and `href()`.
- Generate the Axum `Router` with every page, route handler and action mounted.
- Detect conflicts (two pages on one URL) and fail the build with a clear message naming both files.
- Emit `cargo:rerun-if-changed` for every scanned folder so new files trigger regeneration.

Done when: adding `app/foo/[id]/page.rs` makes `Route::Foo { id }` exist and `/foo/1` respond, with no other change.

### 5.2 Macros (`coldforge-macros`)

- `view!`: JSX-like markup. Attributes, children, `{expr}` interpolation, components, fragments, conditionals and loops as plain Rust. On the server it compiles to string building (fast path, no virtual DOM). In islands it compiles to DOM creation plus signal bindings.
- `#[page]`, `#[layout]`: turn an async fn with Axum-style extractors into a segment handler the router can call.
- `#[action]`: generates a POST endpoint at `/_cf/action/<stable-hash>`, the serde types, a typed client stub for islands, and a form fallback for no-JS.
- `#[island]`: registers the component, makes its props `Serialize + Deserialize`, and wraps the server output in a hydration marker.
- Good error spans. A typo inside `view!` must point at the typo, not the macro call.

### 5.3 View and rendering (`coldforge-view`)

- `View` type that renders to HTML with automatic escaping. Raw HTML only through an explicit `Html::trusted()`.
- Streaming: the response starts with the shell and layouts, `<Await>` and `loading.rs` fill in later as chunks (out-of-order streaming with small inline swap scripts).
- Head management: titles, meta, canonical, Open Graph from `metadata()` functions, merged from layouts to page.

### 5.4 Request pipeline (`coldforge-server`)

1. `middleware.rs` (auth, redirects, headers).
2. Match route.
3. Run every layout and the page **concurrently** (`try_join_all`), then compose them.
4. On `Err`: nearest `error.rs`. On no match: nearest `not_found.rs`.
5. Stream the response.

Also: static files from `public/`, compression, ETags, graceful shutdown, request IDs, `tracing` spans per route.

### 5.5 Actions

- Progressive enhancement: `<ActionForm>` is a real `<form method="post">` that works with JS off, and gets upgraded to fetch when the island loads.
- CSRF protection built in (signed double-submit token), cannot be turned off by accident.
- Validation errors return to the same page with field errors and old input (the Laravel `old()` experience).
- After an action: redirect, or revalidate tags and re-render.

### 5.6 Islands runtime (`coldforge-island`)

- Fine-grained signals (`signal`, `memo`, `effect`): a small core of our own (see section 8).
- Hydration: find `<cf-island>` markers, read props JSON, attach to existing DOM without re-rendering.
- One WASM bundle for all islands in v0. Per-route splitting later.
- Load islands lazily: on visible, on idle, or on interaction (`#[island(load = "visible")]`).
- Budget: hello-world island bundle under 60 KB gzipped.

### 5.7 npm bridge (`coldforge-bridge`)

The feature that sets Coldforge apart from Leptos and Dioxus.

- `<JsIsland src="package:Export" props={...} />` mounts any React component (Preact as a smaller option).
- At build time: collect every `JsIsland` use, generate an entry file, bundle with esbuild or Rolldown. Node is needed **at build time only**, never in production.
- Props pass as JSON. Callbacks from JS back to Rust through typed events.
- SSR for JS islands is out of scope for v0: they render a placeholder on the server and mount on the client.

### 5.8 Caching (`coldforge-cache`)

- `#[page(cache(revalidate = "60s", tags = ["rooms"]))]` for full-page caching.
- `cached(key, tags, ttl, || async { ... })` for data.
- `revalidate_tag("rooms")` from actions.
- `#[page(static)]` plus `fn params() -> Vec<...>` to prerender at build time.
- In-memory store (moka) in v0, Redis adapter later.

### 5.9 CLI and dev loop (`coldforge-cli`)

- `coldforge new my-app` scaffolds a project.
- `coldforge dev` watches files, rebuilds, live reloads the browser over a WebSocket, and keeps server state where possible.
- `coldforge build` builds the server binary in release mode, builds the WASM islands, runs the npm bridge, hashes assets and embeds everything.
- `coldforge start` runs the built binary.
- `coldforge routes` prints the route table.

**The biggest risk is compile time.** Next gives instant HMR, and `cargo build` takes seconds. Plan:
1. Markup-only edits inside `view!` hot reload **without recompiling** (dev builds also parse templates at runtime, as Dioxus does).
2. Logic edits: incremental rebuild, look at hot-patching (Dioxus `subsecond`).
3. Keep the user crate small and the framework precompiled. Recommend `mold` or `lld` and the Cranelift backend for dev.

Target: markup edit visible in under 300 ms, logic edit in under 3 s on the `rooms` example.

### 5.10 Styling and assets

- Global CSS from `styles/`, per-route `page.css` and `layout.css` auto-linked when present.
- Tailwind through its standalone CLI (no Node needed).
- Content-hashed filenames, long cache headers.

### 5.11 Deploy

- One binary, assets embedded (`rust-embed` or our own).
- Generated `Dockerfile` (distroless) on `coldforge new`.
- Config from env vars plus `coldforge.toml`.
- Health endpoint and graceful shutdown out of the box.

## 6. Milestones

| # | Milestone | Done when |
|---|---|---|
| M0 | Decisions and skeleton | Workspace compiles, CI runs, reactive core choice made, `view!` syntax decided |
| M1 | Routing and SSR | `examples/hello` serves nested layouts and dynamic pages from `app/`, typed `Route` enum works |
| M2 | Actions | A form posts, validates, shows field errors, redirects, works with JS off, CSRF enforced |
| M3 | Islands | A counter island hydrates on a server page, bundle under budget |
| M4 | Dev loop | `coldforge dev` with live reload and markup hot reload without recompile |
| M5 | Streaming and errors | `loading.rs`, `error.rs`, `not_found.rs`, `<Await>` all work |
| M6 | npm bridge | Recharts chart renders in `examples/rooms` |
| M7 | Caching and static | Tags, revalidation, prerendered pages |
| M8 | Ship v0.1 | Docs site built with Coldforge itself, `cargo install coldforge-cli`, published crates |

## 7. Not in v0

- Image optimisation pipeline
- i18n routing
- Edge or serverless runtimes
- Compatibility with React Server Components
- Server rendering of npm islands
- A hosting platform

## 8. Decisions to make in M0

- [x] Reactive core: our own, small and single-threaded, in `coldforge-island`. `reactive_graph` is built for multi-threaded SSR, which costs wasm size, and follows Leptos's releases. Decided 05/12/2026 (M3).
- [x] `view!` syntax: JSX-like (`<div>`), parsed with `rstml`. Text goes in string literals (`<p>"Hello"</p>`) so whitespace and punctuation survive on stable Rust. Decided 02/12/2026.
- [x] Bundler for the npm bridge: esbuild, run from the app's `node_modules` (decided in M6, 18/12/2026; see ROADMAP).
- [x] React or Preact as the default target for JS islands? Preact, with `preact/compat` for React libraries; React is a setting (M6).
- [x] Minimum supported Rust version: 1.85 (first with edition 2024), raised to 1.86 in M3 for wasm-bindgen's post-processor, and to 1.91 on 07/12/2026 to take every dependency at its latest (notify 9 needs it). Let-chains are allowed. Raised to 1.100, the latest stable, on 12/12/2026.
- [x] License: MIT OR Apache-2.0 dual.
- [ ] Final name check: GitHub org, coldforge.dev / coldforge.rs domains, trademark search. (crates.io and npm were free on 02/12/2026.)

## 9. Prior art to study

| Project | Take from it |
|---|---|
| Next.js | File conventions, layouts, metadata, caching model |
| Remix / React Router | Parallel loaders, actions, progressive enhancement |
| Astro | Islands, zero JS by default, load directives |
| Leptos | Server functions, SSR with hydration, `reactive_graph` |
| Dioxus | Template hot reload without recompile, `subsecond` hot patching |
| Laravel Rust | How Taylor carried framework conventions into Rust |
| Axum | Extractors, Tower middleware, which we build on directly |
