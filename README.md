# Coldforge

**Pages, layouts and server actions, in one Rust binary.** If you know the Next.js App Router, you already know where the files go. Production runs with no Node, and pages ship no JavaScript unless you add an island.

[![CI](https://github.com/konstantinos193/coldforge/actions/workflows/ci.yml/badge.svg)](https://github.com/konstantinos193/coldforge/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/coldforge.svg)](https://crates.io/crates/coldforge)
[![docs.rs](https://img.shields.io/docsrs/coldforge)](https://docs.rs/coldforge)
[![Downloads](https://img.shields.io/crates/d/coldforge.svg)](https://crates.io/crates/coldforge)
[![MSRV](https://img.shields.io/badge/rustc-1.100%2B-orange.svg)](Cargo.toml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Website](https://img.shields.io/badge/website-coldforge.app-111111.svg)](https://coldforge.app)

**[Website](https://coldforge.app)** · **[Docs](https://coldforge.app/docs)** · **[API reference](https://docs.rs/coldforge)** · **[Blog](https://coldforge.app/blog)** · **[Roadmap](ROADMAP.md)**

![coldforge dev: an edit to app/page.rs reloads the page, a compiler error shows in the browser, and the fix reloads again](.github/assets/coldforge-dev.gif)

> **Status: 0.1.1** ([what is new](https://coldforge.app/blog/coldforge-0-1-1)). Routing, server rendering, layouts, actions, sessions, accounts, uploads, background jobs, email, live pages, error pages, Rust islands, npm components, streaming, caching (with Redis across instances), static pages and prerendering, and markup hot reload work, and [coldforge.app](https://coldforge.app) runs on Coldforge. Releases within 0.1 do not break apps (see [Stability](#stability)). It is new: few apps run on it yet.

## Quick start

```sh
cargo install coldforge-cli
coldforge new my-app
cd my-app
coldforge dev
```

To install without compiling, take the file for your system from the [latest release](https://github.com/konstantinos193/coldforge/releases/latest) (Linux, Windows and macOS, with checksums), or run `cargo binstall coldforge-cli`.

Open <http://127.0.0.1:3000>, edit `app/page.rs` and save: the page rebuilds and reloads, and a compiler error shows in the browser until you fix it.

- `coldforge new my-app --islands` sets up a project with an islands crate and a counter on its home page.
- `coldforge new my-app --db postgres` (or `sqlite`) adds sqlx and a database: migrations applied at startup, the pool in application state, a page that reads a table and an action that writes to it.
- `coldforge new my-app --db postgres --auth` also writes the pages for accounts into your app: sign up, confirm the address, sign in, reset the password, sign out. They work with JavaScript off, and the code is yours.
- In this repository, `cargo run -p hello` serves [examples/hello](examples/hello), with a booking form at `/rooms/1`.

The [guide](https://coldforge.app/docs) walks through a first app.

## A page is an async function

Folders in `app/` are URLs. A page's arguments are Axum extractors, and `view!` renders escaped HTML:

```rust
// app/rooms/[id]/page.rs
use coldforge::prelude::*;

use crate::{AppState, Route};

#[page]
async fn page(Path(id): Path<u32>, State(state): State<AppState>) -> Result<View> {
    let room = state.room(id).ok_or_else(Error::not_found)?;
    Ok(view! {
        <h1>{&room.name}</h1>
        <p>{&room.description}</p>
        <a href={Route::Rooms}>"All rooms"</a>
    })
}
```

`Route` is generated from `app/`, so a link to a page that does not exist, or with a missing parameter, fails to compile.

## Forms post to Rust functions

```rust
#[derive(Deserialize, Validate)]
struct Booking {
    #[validate(range(min = 1, max = 14), message = "Choose from 1 to 14 nights")]
    nights: u8,
}

#[action]
async fn book(State(state): State<AppState>, session: Session, Form(input): Form<Booking>) -> Result<Redirect> {
    state.book(input).await?;
    session.flash("notice", "Booked.");
    Ok(Redirect::back())
}

// in the page
view! {
    <ActionForm action={book}>
        <input {..form.input("nights")} /> // form: FormState<book>, an argument of the page
        {form.error("nights").map(|error| view! { <p class="error">{error}</p> })}
        <button>"Book"</button>
    </ActionForm>
}
```

The rules are stated once: the action runs only when they hold, and `form.input` gives them to the browser, which checks first. CSRF is checked, field errors come back with the old input kept, and the form works with JavaScript off. When the page loads the islands script, the same form posts with `fetch` instead, with no island code of yours; `enhance={false}` keeps a form out of that.

## Islands: Rust in the browser, only where you ask

```rust
// islands/src/lib.rs
#[island(load = "visible")]
pub fn Counter(start: i32) -> View {
    let count = signal(start);
    view! {
        <button on:click={move |_| count.update(|n| *n -= 1)}>"−"</button>
        <output>{count}</output>
        <button on:click={move |_| count.update(|n| *n += 1)}>"+"</button>
    }
}
```

A page uses it as `<Counter start={3} />`. The server renders it, and the browser hydrates that HTML from a small WebAssembly bundle: all of `examples/hello`'s islands are 58.0 KB gzipped, script included, under a 60 KB budget that CI enforces (release builds run `wasm-opt` when it is installed). Pages without an island load none of it. [Islands guide](https://coldforge.app/docs/islands).

## npm components, where Rust has none

```rust
// app/rooms/[id]/page.rs
view! {
    <JsIsland src="./js/Occupancy.jsx" props={Occupancy { room: &room.name, weeks: &weeks }} load="visible">
        <table>{/* the same numbers, for readers without JavaScript */}</table>
    </JsIsland>
}
```

Charts, rich text editors and date pickers come from npm. `<JsIsland>` mounts a React or Preact component in the browser, over the fallback the server rendered inside the tag. `src` is a package (`"recharts:LineChart"`) or a file of the app's (`"./js/Occupancy.jsx"`, which can use any package). At build time, `coldforge::build()` finds every `<JsIsland>` in `app/` and `src/` and bundles it with esbuild from the app's `node_modules`, into hashed chunks embedded in the binary. Node is needed to build only; the server never runs it.

- Preact by default, with `react` and `react-dom` aliased to `preact/compat`, so React libraries work unchanged: `examples/hello` draws a Recharts chart this way. `framework = "react"` under `[js]` in `coldforge.toml` uses React itself.
- `props` is any `Serialize` value, sent as JSON. The component also gets `emit(name, detail)`, which dispatches a bubbling DOM event from the island (so `emit` is not available as a prop name); a Rust island hears it typed with `on_js_event("week", |w: PickedWeek| ...)`.
- Each component is a chunk of its own, loaded only by pages that show it, with the framework fetched with the first one: the loader is about 1 KB gzipped and Preact about 5 KB. `load` takes the same `"visible"`, `"idle"` and `"interaction"` as `#[island]`.
- `src` must be a string literal that names something bundlable, checked by `view!` at compile time. A missing package fails the build with esbuild's message.
- esbuild is found through `COLDFORGE_ESBUILD`, `[js] esbuild` in `coldforge.toml`, the nearest `node_modules`, then `PATH`. `COLDFORGE_SKIP_JS=1` builds without the bundle; pages then show their fallbacks.
- `coldforge build` prints what each component costs a page, gzipped, and `budget_kb` under `[js]` fails the build when one goes over.
- `coldforge new --js` starts a project with `package.json` (Preact, esbuild), a component in `js/`, and a Dockerfile that runs `npm ci` in a stage the final image does not keep.

## What is in it

**Routing and rendering** ([routing](https://coldforge.app/docs/routing), [components](https://coldforge.app/docs/components))

- Folders become routes: `[id]`, `[...slug]`, `[[...slug]]`, `(group)` and `_private`. `route.rs` holds plain HTTP handlers for APIs and webhooks.
- Layouts nest, and every layout and the page of a route load in parallel.
- `metadata()` sets titles, descriptions, canonical URLs and Open Graph tags, merged from the outer layout down to the page.
- `not_found.rs` and `error.rs` render inside the layouts above them, with the right status.
- `<Await future={...}>` streams slow parts: the page is sent at once with a fallback in their place, and each block follows in the same response as it resolves, in whatever order they finish. `streaming = "in-order"` under `[server]` writes each block in place instead, in page order, so readers without JavaScript see them too.
- `loading.rs` in a folder is shown where its page goes while the page is still rendering, inside the layouts above it, and the page follows in the same response.
- `#[page(static)]` renders a page when the server starts and serves it from memory until `revalidate_tag` drops it. `static(params = guides)` names an async function listing the URLs of a page with parameters to render too (it may take `State` and return a `Result`), and `coldforge build --prerender dist` writes every static page and embedded file to a folder for a CDN.
- `#[page(cache(revalidate = "60s", tags = ["rooms"]))]` keeps a page in memory and serves it stale while it renders again; `cached(...)` does the same for data, and `revalidate_tag("rooms")` in an action drops both. Forms on cached pages still get each visitor's own CSRF token.
- Several instances: with the `redis` feature and `COLDFORGE_REDIS_URL`, every instance shares cached pages and `shared_cached` values, `revalidate_tag` reaches all of them, and `RedisStore` keeps sessions where each finds them.
- `<Live tags=["rooms"]>` keeps a list up to date in every open page: when an action calls `revalidate_tag("rooms")`, each browser gets the new version, through its own session and guard, on every instance with Redis. `Topic<T>` sends typed events to `route.rs` handlers and islands. [Live pages](https://coldforge.app/docs/live).
- Links open at once in browsers with speculation rules: the page is fetched while the pointer rests on the link, and never shown after a change. `[links]` in `coldforge.toml` sets how eager it is, and turns CSS page transitions on. [Faster links](https://coldforge.app/docs/links).
- `guard.rs` decides who gets into a folder, before its layouts, pages, handlers and actions run.
- `app/middleware.rs` can reject, redirect or rewrite any request, in plain Axum.
- Components have typed props; a missing or unknown prop is a compile error. Files in `_components/` are imported with no `mod` lines.
- `coldforge routes` prints the route table, with the URLs each `error.rs` and `not_found.rs` covers.

**Forms and state** ([actions](https://coldforge.app/docs/actions), [sessions](https://coldforge.app/docs/sessions))

- `#[action]` functions with CSRF, field errors, redirects and flash messages.
- `#[derive(Validate)]`: required, email, length, range, pattern or your own function, checked by the server and given to the browser as attributes. `FormMessages` translates what they say.
- File uploads with `Multipart`, up to 10 MiB by default; `max_upload_bytes` in `coldforge.toml` or `COLDFORGE_MAX_UPLOAD_BYTES` changes it, and `#[action(upload = "50MB")]` for one action. Large ones wait on disk, not in memory.
- `Session`: typed values and flash messages in an encrypted cookie (XChaCha20-Poly1305), no store to run. `session.renew()` on sign-in rotates the CSRF token; a `SessionStore` (`MemoryStore`, or `RedisStore` with the `redis` feature) keeps the data server-side so `Sessions::revoke` ends a session at once.
- Islands call actions through a typed `ServerAction<T>` stub, checked at compile time against the action's form.

**Data, email and accounts** ([jobs and email](https://coldforge.app/docs/jobs), [accounts](https://coldforge.app/docs/accounts))

- `jobs::enqueue` saves work in the app's own SQLite or PostgreSQL database, in the transaction that needs it. It is retried with a growing delay and run by one worker at a time; `Schedule` runs jobs every hour or night, once across instances. Features `sqlite` and `postgres`.
- `Mailer` sends email written with `view!` over SMTP, as HTML and text. In development nothing is sent: read it at `/_cf/mail`. Feature `mail`.
- `hash_password`, `check_password` (Argon2id, the same time without an account), one-time `Token`s and `Attempts` per account, which `--auth`'s pages use. Feature `accounts`.

**Islands** ([islands](https://coldforge.app/docs/islands))

- `signal`, `memo` and `effect`; `{move || ...}` for text, attributes or whole views that follow signals; `each(...)` for keyed lists that keep each row's state, and `each_item(...)` when items change under the same key.
- Load on page load, `"visible"`, `"idle"` or `"interaction"` (a click before the island is ready is replayed).
- JavaScript through wasm-bindgen, with `inline_js` or `module = "/js/file.js"`, served under content hashes. No bundler and no Node.

**npm components** ([npm components](#npm-components-where-rust-has-none))

- `<JsIsland src="package:Export" props={...}>` mounts a Preact or React component over a server-rendered fallback, bundled by esbuild at build time and embedded in the binary.

**Styles and files** ([styles and Tailwind](https://coldforge.app/docs/configuration#styles))

- Every `.css` in `styles/` is joined into one hashed, immutable stylesheet, linked by `<Head />`. Relative `url(...)`s resolve as if `styles/` were the site root, so `styles/pages/card.css` reaches `public/images/card.png` with `url(../images/card.png)` (or `url(/images/card.png)` from anywhere). Leading `@import`s move to the top of the bundle; a relative `@import` is a build error, since every file in `styles/` is in the bundle already.
- Tailwind v3 and v4 compile at build time with Tailwind's standalone CLI. Coldforge never downloads it; it uses `COLDFORGE_TAILWIND`, `[styles] tailwind` in `coldforge.toml`, or `tailwindcss` on `PATH`.
- `public/` is embedded in the binary and served with ETags and single byte ranges (`206`), so audio and video can seek. Nothing is read from disk at runtime.
- `asset!("/images/card.png")` gives `/images/card.<hash>.png`, served with a year-long immutable cache, and fails to compile when the file is missing.

**Secure by default** ([post-quantum HTTPS](https://coldforge.app/docs/encryption), [deploying](https://coldforge.app/docs/deploying))

- HTTPS with the `tls` feature: rustls with hybrid `X25519MLKEM768` key exchange (RFC 10024), which current browsers choose. Renewed certificates are picked up without a restart (checked every minute, and on `SIGHUP`). Behind a proxy, Coldforge serves plain HTTP.
- A `Content-Security-Policy` with a per-response nonce (take `CspNonce` for your own inline scripts), `nosniff`, `X-Frame-Options`, `Referrer-Policy` and HSTS over HTTPS.
- Connection timeouts, header size limits and a per-visitor rate limit on actions, and on `route.rs` handlers if you turn it on (`[rate_limit]` in `coldforge.toml`). The plain HTTP port speaks HTTP/1.1 only; HTTP/2 comes with HTTPS, with Rapid Reset protection and an idle timeout.
- CSRF refuses posts the browser marks cross-site or same-site, and over HTTPS the CSRF and session cookies carry the `__Host-` prefix, so a sibling subdomain cannot plant them.
- `view!` escapes everything, writes `javascript:` URLs in dynamic `href`, `src` and `action` values as `about:blank#blocked`, and refuses dynamic content inside `<script>` and `<style>` at compile time.
- `app/middleware.rs` also guards the page a failed action shows again, SVG files from `public/` are sandboxed, and error answers are never cached.
- The build fails if `public/` holds something that looks like a secret, a key or a database.
- `COLDFORGE_TRUSTED_PROXIES` names your proxies, so the rate limit and `ClientIp` see visitors.
- [`tests/security`](tests/security) replays the classes of every Next.js security advisory as 36 attack tests against a fixture app.

**Running it** ([CLI](https://coldforge.app/docs/cli), [configuration](https://coldforge.app/docs/configuration), [testing](https://coldforge.app/docs/testing))

- `coldforge dev` rebuilds on save, reloads the browser, and keeps the last good build running when one fails. An edit that changes only the HTML in `view!`s reaches the running app without a rebuild: visible in about 160 ms on Linux, against 1.6 s for a logic edit on hello.
- `coldforge build` makes one binary with every asset inside; `coldforge new` also writes a distroless Dockerfile.
- A package with several binaries picks its server with `--bin <name>` on `dev`, `build` and `start`, or Cargo's `default-run`. Every command answers `--help`.
- `coldforge.toml` plus environment overrides, `GET /_cf/health` for liveness, graceful shutdown. Production refuses to start without `COLDFORGE_SECRET`.

## Stability

From 0.1 on, 0.1.x releases do not break apps: what the [`coldforge` crate's docs](https://docs.rs/coldforge) show, the file names in `app/`, the settings in `coldforge.toml` and the `COLDFORGE_*` variables keep working, and a breaking change waits for 0.2. The other `coldforge-*` crates are internals: depend on `coldforge` only. Raising the minimum Rust version, or axum to a new breaking version, waits for 0.2 as well.

## Principles

1. **Server first.** A page ships no WebAssembly or JavaScript unless it contains an island.
2. **The compiler checks the app.** Routes, links, action calls and props are typed.
3. **Conventions over configuration.** The `app/` folder is the router.
4. **No waterfalls.** Every layout and page in a route loads in parallel.
5. **One binary.** All assets are embedded in a single executable.
6. **Do not fight npm.** Rust by default, npm components as an escape hatch (`<JsIsland>`).
7. **Stand on existing crates.** Axum, Tower, Tokio and serde. Write only what is new.

## Is it the right framework for you?

Coldforge is a thin layer over Axum, aimed at server-rendered apps with forms and a little interactivity. The website compares it honestly with the alternatives: [Rust web frameworks](https://coldforge.app/compare), [Axum](https://coldforge.app/compare/axum), [Leptos](https://coldforge.app/compare/leptos) and [Next.js](https://coldforge.app/compare/nextjs).

## Workspace

| Crate | Purpose |
|---|---|
| [`coldforge`](https://crates.io/crates/coldforge) | The crate apps depend on: re-exports and prelude |
| [`coldforge-cli`](https://crates.io/crates/coldforge-cli) | The `coldforge` command: `new`, `dev`, `build`, `start`, `routes` |
| `coldforge-router` | Scans `app/` and generates typed routes |
| `coldforge-macros` | `view!`, `#[page]`, `#[layout]`, `#[action]`, `#[island]` |
| `coldforge-view` | `View`, HTML rendering and escaping |
| `coldforge-server` | Axum integration, request pipeline, TLS |
| `coldforge-island` | Islands runtime: signals, hydration |
| `coldforge-bridge` | npm components: finds `<JsIsland>`s and bundles them with esbuild |
| `coldforge-cache` | Reserved: the route and data cache lives in `coldforge-server` (`coldforge::cache`) |

## Roadmap

| # | Milestone | Status |
|---|---|---|
| M0 | Decisions and skeleton | Done |
| M1 | Routing and SSR | Done |
| M2 | Actions | Done |
| M3 | Islands | Done for v0.1; a smaller download is next |
| M4 | Dev loop | Done: live reload, markup hot reload without recompiling |
| M5 | Streaming and errors | Done: `<Await>` (out of order or in order), `loading.rs`, error and not-found pages |
| M6 | npm bridge | Done for v0.1: `<JsIsland>` with esbuild and Preact, typed events |
| M7 | Caching and static | Done for v0.1: page and data cache, tags, static pages, prerendering, Redis |
| M8 | Ship v0.1 | Done |
| M9 to M14 | After 0.1 | Planned: faster links, declared validation, email and jobs, accounts, live pages, faster rebuilds |

Details, open items and rejected ideas are in [ROADMAP.md](ROADMAP.md); the design is in [PLAN.md](PLAN.md).

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and [GOVERNANCE.md](GOVERNANCE.md) for how decisions are made. Everyone taking part agrees to the [Code of Conduct](CODE_OF_CONDUCT.md).

Found a security issue? Do not open a public issue. See [SECURITY.md](SECURITY.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

Next.js is a trademark of Vercel, Inc. Coldforge is not affiliated with or endorsed by Vercel.
