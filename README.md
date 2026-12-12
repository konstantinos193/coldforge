# Coldforge

**Pages, layouts and server actions in one Rust binary, with no Node in production.** If you know the Next.js App Router, you already know where the files go.

[![CI](https://github.com/konstantinos193/coldforge/actions/workflows/ci.yml/badge.svg)](https://github.com/konstantinos193/coldforge/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

**Website and guide:** [coldforge.app](https://coldforge.app) · [Docs](https://coldforge.app/docs) · [API reference](https://docs.rs/coldforge)

![coldforge dev: an edit to app/page.rs reloads the page, a compiler error shows in the browser, and the fix reloads again](.github/assets/coldforge-dev.gif)

> **Status: pre-alpha.** Routing and server rendering (M1) and actions (M2) work: `app/` folders become typed routes, layouts nest, `view!` renders escaped HTML, and forms post to `#[action]` functions with CSRF protection, field errors and redirects, JavaScript optional. The `coldforge` command creates projects and runs them with rebuild on save and live reload. Islands (M3) have started: a Rust `#[island]` renders on the server and hydrates in the browser from a small WebAssembly bundle. Markup hot reload is next. The design lives in [PLAN.md](PLAN.md) and work is tracked against its milestones.
>
> Try it:
>
> ```sh
> cargo install coldforge-cli
> coldforge new my-app
> cd my-app
> coldforge dev
> ```
>
> Then open <http://127.0.0.1:3000>, edit `app/page.rs` and save: the page rebuilds and reloads. For an app with a database, `coldforge new my-app --db sqlite` adds sqlx and SQLite: a `migrations/` folder applied at startup, the pool in application state, a page that reads a table and an action that writes to it. For a bigger example, `cargo run -p hello` in this repository serves [examples/hello](examples/hello), with a booking form at `/rooms/1`.

## The idea

Pages are **cold**: rendered to HTML on the server, zero JavaScript by default. Only the parts you mark as islands **heat up** in the browser.

Planned for M6, not built yet: when the ecosystem has something Rust does not (charts, rich text editors, date pickers), you will drop in an npm component as an island instead of rewriting it.

```rust
use coldforge::prelude::*;

#[page]
async fn page(Path(id): Path<u32>, db: State<Db>) -> Result<View> {
    let room = db.room(id).await?;
    Ok(view! {
        <h1>{room.name}</h1>
        <BookButton room_id={room.id} />
    })
}
```

## Principles

1. **Server first.** A page ships no WASM or JS unless it contains an island.
2. **The compiler checks the app.** Routes, links, action calls and props are typed.
3. **Conventions over configuration.** The `app/` folder is the router.
4. **No waterfalls.** Every layout and page in a route loads in parallel.
5. **One binary.** `coldforge build` produces a single executable with all assets embedded.
6. **Do not fight npm.** Rust everywhere by default, npm components as an escape hatch (planned, M6).
7. **Stand on existing crates.** Axum, Tower, Tokio, serde. Write only what is new.

## Routing and rendering conventions

### Metadata and head management

Put `<Head />` inside the root layout's `<head>`. A page or layout can export a `metadata()` function:

```rust
pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Rooms")
        .description("Find your room")
        .canonical("/rooms")
        .open_graph("type", "website")
        .open_graph("title", "Rooms")
}
```

Metadata functions may be async, take request-parts extractors such as `Path`, `Query` and `State`, and return `Result<Metadata>`. They run concurrently with layouts and the page. Values merge from the outermost layout down to the page: the child replaces the title, canonical URL or tag with the same key, and inherits everything else. Values are escaped, and unsafe canonical schemes are omitted. Use metadata instead of hard-coded title or description tags when child routes need to override them.

### Error and not-found pages

`not_found.rs` and `error.rs` are pages (a `#[page]` function, any extractors, an optional `metadata()`) shown in place of one that failed. Each takes effect from its folder down.

- A page or layout that fails with `404` (for example `Error::not_found()`) shows the nearest `not_found.rs`. Any other `4xx` or `5xx` shows the nearest `error.rs`. A `404` with no `not_found.rs` above it uses `error.rs`.
- The boundary renders inside the layouts above it, which already rendered, and the response keeps the failure's status and headers. A page's boundary is in its own folder or above; a layout's is strictly above its folder, since the boundary renders inside that layout. When several segments fail, the outermost decides.
- A `GET` or `HEAD` for a URL that matches no route and no public file shows the `not_found.rs` of the deepest folder matching the start of the URL, with status `404`. Its layouts see the parameters of that folder, as on a page there.
- Redirects and form errors (`Invalid`) are answers, not failures, and pass through. With no boundary above a failure, the plain response is sent as before. If the boundary itself fails, the original error is sent.

The `PageError` extractor gives the status and the message to show. A `4xx` made with `Error::new` shows its message; a `5xx` shows only its reason ("Internal Server Error"), never its cause.

```rust
#[page]
async fn page(error: PageError) -> View {
    view! { <h1>{error.status().as_u16()}</h1><p>{error.message()}</p> }
}
```

### Request middleware and public files

`app/middleware.rs` runs before matching every external request, including actions, public files and missing routes. The page an action shows again after `Invalid` goes through it too, so it cannot be used to reach a page the middleware guards. It can reject, redirect, rewrite the request URI, or call `next.run(request)` and change the response. Axum request-parts extractors, including `State<AppState>`, work before the final `Request` and `Next` arguments.

```rust
use coldforge::axum::{extract::Request, middleware::Next, response::Response};

pub async fn middleware(request: Request, next: Next) -> Response {
    next.run(request).await
}
```

Files in `public/` are served at the root URL, with content types, GET/HEAD support, weak SHA-256 ETags and `If-None-Match` responses. Routes take precedence over public files. Assets are embedded at build time, so changing a public file requires rebuilding; hidden files and folders are omitted, and symlinks are rejected. No request-controlled path is opened on disk.

The generated router installs gzip negotiation, server-generated `x-request-id` headers, and `http.request` tracing spans labelled with matched route templates, not raw URLs or queries. Responses with `Set-Cookie`, `Cache-Control: private` or `no-store` are not compressed, including CSRF-bearing forms. Install a tracing subscriber in your executable to collect spans.

### Deploying

Build with `cargo build --locked --release` and run the binary behind a TLS-terminating reverse proxy. Coldforge embeds `public/` and `styles/` in the binary. `coldforge new` also writes a Dockerfile that builds the app from its lockfile and runs it in a non-root distroless image. Generate and commit a lockfile before building the image.

`coldforge::serve` reads `coldforge.toml` from the process working directory when the file is present.

```toml
[server]
host = "127.0.0.1"
port = 3000
mode = "development"
shutdown_timeout_seconds = 30
request_timeout_seconds = 60
max_concurrent_requests = 64
max_upload_bytes = 10485760
```

`HOST`, `PORT`, `COLDFORGE_ENV`, `COLDFORGE_SHUTDOWN_TIMEOUT`, `COLDFORGE_REQUEST_TIMEOUT`, `COLDFORGE_MAX_CONCURRENT_REQUESTS`, and `COLDFORGE_MAX_UPLOAD_BYTES` override the corresponding settings. Restart `coldforge dev` after changing the listen address. In production, set `COLDFORGE_ENV=production` and supply `COLDFORGE_SECRET` through the process environment. Use the same randomly generated secret of at least 32 bytes across instances and restarts. Production mode requires a secret at startup, sets `Secure` on framework cookies, and disables the dev indicator.

Use `GET /_cf/health` or `HEAD /_cf/health` as a liveness probe. The generated router responds with `200` independently of application middleware and concurrency. It reserves `/_cf` for framework endpoints and assets. Add an application readiness endpoint for dependencies such as a database.

In production, the generated router returns `503` when all handler slots are occupied and `504` when an async handler exceeds its deadline to produce a response. Configure streaming body and background job lifetimes in the app. On Ctrl+C or Unix SIGTERM, `serve` stops accepting connections and waits up to the configured shutdown timeout for in-flight requests.

### Forms that do not fit their type

`Form<T>` in the prelude is Coldforge's, not Axum's. When the body does not fit `T` (a missing field, `two` where `T` wants a number, a field a `deny_unknown_fields` type refuses), it answers `Invalid` instead of a plain `422`, so the form's page renders again with "Fill in this field." or "Enter a valid value." next to the field and the old input kept. Only the first problem is reported, in generic words; for your own messages and every problem at once, take the fields as `String` and validate them in the action.

Actions are found by scanning `app/` (`page.rs`, `layout.rs`, `route.rs` and `actions.rs`). An `#[action]` anywhere else fails the build with an error naming the function, instead of answering 404 when its form is posted.

### Stylesheets

Put CSS in `styles/` next to `app/`. At build time every `.css` file there is joined in path order (`00-reset.css` before `10-layout.css`) into one file served at `/_cf/styles.<hash>.css`, and `<Head />` links it on every page. The URL changes with the CSS, so it is cached for a year (`immutable`). Add page-specific stylesheets with `Metadata::new().stylesheet("/rooms.css")`; they add up from the layouts to the page, each linked once.

#### Tailwind

A stylesheet in `styles/` that imports Tailwind (`@import "tailwindcss";` for v4, or `@tailwind` directives for v3) is compiled at build time by Tailwind's [standalone CLI](https://github.com/tailwindlabs/tailwindcss/releases), with no Node. Its output takes the file's place in the bundle and is hashed with the rest, minified in release builds. The CLI runs from the project root, so Tailwind v4 finds class names in `app/` and the rest of the project on its own; add `@source "../app";` to the entry file to be explicit. Changing a file under `app/`, `src/` or `styles/` rebuilds it, and so does `coldforge dev`.

Coldforge never downloads the CLI. It looks for it in this order: the `COLDFORGE_TAILWIND` environment variable, `[styles] tailwind = "path/to/tailwindcss"` in `coldforge.toml` (relative to the project), then `tailwindcss` on `PATH`. A Tailwind stylesheet with no CLI found fails the build with a message saying so. Projects without one never need the binary, and the production binary stays a single file with the CSS inside it.

### File uploads

Give the form `files={true}` and read it in the action with `Multipart`:

```rust
<ActionForm action={upload} files={true}>
    <input name="caption" />
    <input type="file" name="photo" />
    <button>"Upload"</button>
</ActionForm>

#[action]
async fn upload(mut form: Multipart) -> Result<Redirect> {
    while let Some(field) = form.next_field().await? {
        let name = field.name().unwrap_or_default().to_owned();
        if name == "photo" {
            let bytes = field.bytes().await?;
            // ... store it
        }
    }
    Ok(Redirect::back())
}
```

The CSRF token travels in the multipart body like any form's, and `Multipart` skips Coldforge's own `_cf_` fields. An upload is at most 10 MiB by default (`coldforge::multipart::UPLOAD_LIMIT`), held in memory; a larger one is refused with `413`. Change the limit with `max_upload_bytes` under `[server]` in `coldforge.toml`, or `COLDFORGE_MAX_UPLOAD_BYTES`; it covers the whole upload, all fields together. Text fields are kept as old input when the action answers `Invalid`.

### Sessions

Take `Session` as an argument in a page, layout, action, `route.rs` handler or `middleware.rs`. It keeps typed values and one-time flash messages across requests:

```rust
#[action]
async fn sign_in(session: Session, Form(input): Form<SignIn>) -> Result<Redirect> {
    session.insert("user_id", check_password(&input).await?)?;
    session.flash("notice", "Welcome back.");
    Ok(Redirect::to(Route::Account))
}

#[layout]
async fn layout(children: Children, session: Session) -> View {
    let notice = session.take_flash("notice");
    view! { {notice.map(|n| view! { <p class="notice">{n}</p> })} {children} }
}
```

`get` reads a value back as the type asked for (`None` if missing or another type), `remove` takes it out, and `clear` forgets everything and deletes the cookie, for signing out. A "signed-in user" extractor built on `Session` is in the website's Sessions page.

The whole session lives in the `cf_session` cookie, encrypted with XChaCha20-Poly1305 under a key derived from `COLDFORGE_SECRET`. Store IDs to stay within the 4 KB cookie limit. An oversized cookie fails the request with a 500. Sessions last 14 days after the last write and renew when used after half of that time. Changing the secret ends every session. The cookie is `HttpOnly`, `SameSite=Lax`, and `Secure` in production or behind HTTPS, where it is named `__Host-cf_session` so a sibling subdomain cannot plant one (upgrading from a release that used `cf_session` over HTTPS signs everyone out once). Responses that use the session receive `Cache-Control: private, no-store`.

### HTTPS and post-quantum key exchange

Coldforge's own cryptography is symmetric: sessions use XChaCha20-Poly1305 and CSRF tokens use HMAC-SHA256, each with a 256-bit key, and a quantum computer does not break either. The public-key part of a site is the TLS handshake, and traffic recorded today could be decrypted once large quantum computers exist. Close that gap with hybrid key exchange, X25519 together with ML-KEM-768 (FIPS 203), standardised for TLS 1.3 in RFC 10024, in one of two ways. The key stays secret unless both halves are broken, so Coldforge never accepts pure ML-KEM. Why this setup, how to check it, and what is not post-quantum yet: [Post-quantum HTTPS](https://coldforge.app/docs/encryption) on the website.

**Behind a proxy** (the usual setup): Coldforge serves plain HTTP and the proxy terminates TLS. Use one that supports `X25519MLKEM768`: Caddy built with Go 1.24 or later offers it by default; nginx built against OpenSSL 3.5 or later needs `ssl_ecdh_curve X25519MLKEM768:X25519;`. Have the proxy send `X-Forwarded-Proto: https` so cookies get `Secure`.

**Directly**: enable the `tls` feature and point two variables at PEM files.

```toml
coldforge = { version = "0.0.4", features = ["tls"] }
```

```sh
COLDFORGE_TLS_CERT=cert.pem COLDFORGE_TLS_KEY=key.pem ./my-app   # listening on https://...
```

`serve()` then uses rustls with aws-lc-rs, accepts X25519MLKEM768 (and the P-256 hybrid), and falls back to X25519 for clients without it. Browsers choose the group, and current Chrome, Firefox and Safari choose the hybrid. HTTP/2 and HTTP/1.1 are offered through ALPN, and cookies get `Secure`. Setting only one of the variables, or setting them in a build without the feature, stops the server with an error instead of serving plain HTTP. The feature builds aws-lc, so it needs a C compiler. Certificates are read at start-up; restart to renew.

### Secure by default

What the scanners on our production servers ask for (`/.env`, `/.git/config`, `/wp-login.php`, `/actuator/env`, `/_next/image`, `/../../etc/passwd`) gets a `404` from a Coldforge app: `public/` is embedded at build time, nothing is read from disk at runtime, and there is no PHP or remote image proxy. On top of that, with nothing to configure:

- **Connections**, plain or HTTPS: the first request must start, and headers must arrive, within 10 s; headers over 64 KiB get `431`; at most 10,000 connections at once; the plain port speaks HTTP/1.1 only (no cleartext HTTP/2), while HTTP/2 comes with HTTPS and ALPN, where streams are capped, Rapid Reset is cut off and a connection with no request in flight for 10 s is closed with a GOAWAY. Form bodies get 30 s, uploads 120 s.
- **Headers** on every response: a `Content-Security-Policy` on pages (scripts only from the site or with the response's nonce, no framing, no `<base>`, forms post only to the site), `nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy`, `Cross-Origin-Opener-Policy`, `Permissions-Policy`, and HSTS over HTTPS. Set a header yourself to replace Coldforge's.
- **Actions** are rate limited per visitor (a burst of 20, then one per second), on top of the CSRF check. The check refuses posts the browser marks `Sec-Fetch-Site: cross-site` or `same-site`, and over HTTPS the token cookie is `__Host-cf_csrf`, which a sibling subdomain cannot set (cookie tossing). After upgrading, a form left open is refused once and reloading it fixes that.
- **The build fails** if `public/` holds something that looks like a secret, a key, a database or a backup.

Your own inline scripts need the nonce:

```rust
#[page]
fn home(nonce: CspNonce) -> View {
    view! { <script nonce={nonce.as_str()}>"startClock()"</script> }
}
```

Behind a proxy, tell Coldforge which addresses are proxies, so `ClientIp` and the rate limit see visitors instead of the proxy. `X-Forwarded-For` from anyone else is ignored:

```sh
COLDFORGE_TRUSTED_PROXIES="127.0.0.1, 10.0.0.0/8" ./my-app
```

### Components and attributes

Component props are required unless marked with `#[prop(optional)]` (uses `Default`) or `#[prop(default = expression)]`:

```rust
#[component]
fn Badge(label: String, #[prop(default = 1)] count: u32) -> View {
    view! { <span>{label} ": " {count}</span> }
}
```

`<Badge label="Rooms" />` uses the default count. Missing required props, unknown props and wrong types fail to compile. A full props value can be spread with `<Badge {..props} count={3} />`; explicit props override the spread. At most one props spread is accepted.

HTML elements accept attribute collections: `<button {..attributes}>"Book"</button>`, where `attributes` can be an `Attributes` value, an array/slice/vector of name-value pairs, or a `BTreeMap`. Values use the usual escaping and boolean rules; malformed names cannot inject attributes. For mixed value types, use `Attributes::new().set("class", "book").set("disabled", false)`. Element spreads are emitted in source order; avoid duplicate HTML attribute names.

URL attributes (`href`, `src`, `action`, `formaction`, `xlink:href`, `poster`, `data`) set from an expression are checked. A value that starts with `javascript:` or `vbscript:` (any case, with leading spaces or tabs and newlines inside the scheme, as browsers read it) is written as `about:blank#blocked`, and so is `data:` in `href`, `action` and `formaction`. `data:` images in `src` still work. Literal values you write in the template are left as written.

`<ActionForm action={book} class="booking" id="booking-form">...</ActionForm>` supports optional styling props and an `attributes={attributes}` collection. Its POST method, typed action and urlencoded encoding cannot be overridden through that collection.

Files inside `_components/` are declared automatically under `crate::_components`. For example, `app/_components/badge.rs` is imported with `use crate::_components::badge::*;`, and `app/rooms/_components/card.rs` with `use crate::_components::rooms::card::*;`. No manual `mod` declarations are needed. The glob import brings both the component and its generated props type into scope. Route folder names form the namespace, with brackets/parentheses removed and hyphens replaced by underscores; names must remain valid Rust identifiers, and collisions are build errors.

### Islands

A page ships no JavaScript. The interactive parts are islands: components in the app's `islands/` crate, marked `#[island]`. The server renders them into the page like any component, and the browser hydrates that HTML. It binds the buttons and the changing parts without rendering anything again.

```rust
// islands/src/lib.rs
use coldforge::prelude::*;

#[island]
pub fn Counter(start: i32) -> View {
    let count = signal(start);
    let doubled = memo(move || count.get() * 2);
    view! {
        <button on:click={move |_| count.update(|n| *n -= 1)}>"−"</button>
        <output>{count}</output>
        <button on:click={move |_| count.update(|n| *n += 1)}>"+"</button>
        <p>"Doubled: " {doubled}</p>
        <button disabled={move || count.get() == start} on:click={move |_| count.set(start)}>"Reset"</button>
    }
}
```

A page uses it as a tag: `<Counter start={3} />`. `coldforge new my-app --islands` creates a project with all of the setup below in place and a counter on its home page. The setup:

- `islands/` is a crate of its own (`coldforge = { ..., default-features = false, features = ["island"] }`), and the app depends on it. Server code cannot leak into the browser, because the islands crate cannot reach the app.
- The app's build script, `coldforge::build()` with the `build-islands` feature, compiles that crate to WebAssembly (`rustup target add wasm32-unknown-unknown`) and runs wasm-bindgen on it. The wasm and a small script are embedded in the binary under content hashes. No other tool is needed, and Node never is. In release builds, binaryen's `wasm-opt` shrinks the wasm by a few percent more if it is installed.
- Only pages that render an island load the script, through `<Head />` (or at the end of the page without it). `examples/hello` ships all its islands (the counters and the booking form) as one 45 KB gzipped download, script included, in a release build, or 39 KB with `wasm-opt`.

In an island's `view!`:

- `signal(value)` holds state; `memo(f)` derives from it; `effect(f)` runs code when they change, in the browser only.
- `{count}`, `{doubled}` and `{move || ...}` are text that follows the signals they read. Attribute values written the same way follow them too: `disabled={move || busy.get()}`.
- `on:click={move |event| ...}` attaches a listener. The handler gets a `web_sys::Event`, and it is type-checked in the server build too.
- Anything else, like `{name}` or `{items.len()}`, renders once on the server and stays as it is.
- A `{move || ...}` that returns a view changes the markup itself: `{move || open.get().then(|| view! { <p>"Details"</p> })}` shows and hides it. The closure may return text, numbers, a view, or an `Option` or `Vec` of those (other values: call `.to_string()`). When it runs again, what it showed is removed, with the signals, effects and listeners it created, and the new view is created in its place.
- `{each(move || tasks.get(), |task| task.id, |task| view! { <li>{task.text}</li> })}` keeps a list in step with a signal. Rows are matched by key: a row that stays keeps its nodes and state (a ticked box, typed text, focus), moved into place if the order changed; new keys get new rows, and rows whose key is gone are removed with their signals. Only `items` is watched; signals read while a row is built do not rebuild the list.
- `on_cleanup(f)` runs `f` when the effect that registered it runs again, or when the part or row that owns it goes: for timers and listeners of your own.
- Props travel to the browser as JSON, so they must be `Serialize + Deserialize`. Islands take no children and no generics, and their names must be unique in the crate.

By default an island starts as soon as the page loads. `#[island(load = "...")]` makes it wait:

- `"visible"`: when it comes within 200 pixels of the viewport, for anything below the fold.
- `"idle"`: once the page has loaded and the browser has nothing else to do.
- `"interaction"`: on the first hover, focus or touch. A click that arrives before the island is ready is held and replayed once it is, so it is never lost.

The wasm is fetched only when the first island on the page is due, so a page whose islands all wait downloads none of it until then. `examples/hello` shows both at `/counter/lazy`, and `"idle"` at `/counter/idle`.

`examples/hello` shows a list that hides, shows and reorders at `/counter/list`.

Views created in the browser carry their static markup, written by `view!` at compile time with each dynamic part left as an empty pair of markers. Creating one parses that markup once (through a `<template>`) and then binds it exactly as hydration binds the server's HTML, so the wasm holds no HTML rendering code.

#### Using JavaScript from an island

An island can call JavaScript through wasm-bindgen, inline or from a file in the islands crate:

```rust
// islands/src/lib.rs
use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = "export function beep() { new Audio('/beep.mp3').play(); }")]
extern "C" {
    fn beep();
}

// islands/js/clipboard.js is an ES module; "/" is the islands crate's root.
#[wasm_bindgen(module = "/js/clipboard.js")]
extern "C" {
    fn copy(text: &str);
}
```

Each snippet and file is served as a module of its own under `/_cf/islands/snippets/`, with a content hash in the name and a long cache lifetime, and the island script imports it from there. Editing the file rebuilds the islands. There is no bundler, so a module cannot import another relative file (`./x.js`); the build fails and says so. Keep to one file per module, or import an absolute URL. Each module adds a request the first time an island loads, so a large library belongs in an npm island instead.

#### Calling actions from islands

An island calls a server `#[action]` through a stub that names the action and the form it reads. The islands crate cannot see the server's code, so the stub lives there, and the action points back at it:

```rust
// islands/src/lib.rs
#[derive(Serialize, Deserialize)]
pub struct BookingForm { pub room: u32, pub name: String, pub nights: String }

pub const REQUEST_BOOKING: ServerAction<BookingForm> = ServerAction::new("request_booking");

// app/rooms/[id]/page.rs
#[action(client = my_islands::REQUEST_BOOKING)]
async fn request_booking(State(state): State<AppState>, session: Session, Form(form): Form<BookingForm>) -> Result<Redirect> {
    let request = state.check_booking(&form)?; // an `Invalid` with field errors
    session.flash("notice", format!("Thanks {}, we got your request.", request.name));
    state.request_booking(request);
    Ok(Redirect::back())
}
```

`client = ...` is checked at compile time: a stub with another name, or one that sends something other than the `T` of the action's `Form<T>`, does not build. In the island, call it from a handler:

```rust
<button on:click={move |event: Event| {
    event.prevent_default();
    let form = BookingForm { room, name: form_value(&event, "name").unwrap_or_default(), /* ... */ };
    spawn(async move {
        match REQUEST_BOOKING.call(&form).await {
            Ok(done) => notice.set(done.flash("notice").map(str::to_owned)),
            Err(CallError::Invalid(errors)) => name_error.set(errors.error("name").map(str::to_owned)),
            Err(error) => message.set(Some(error.to_string())),
        }
    });
}}>"Ask"</button>
```

- The call is the same form post `<ActionForm>` makes, to the same URL, through the same checks: CSRF, the 2 MiB and 30 second limits, `Form<T>`, the rate limit. Only the answer differs. Field errors come back as `CallError::Invalid` with `422` instead of the page again; a redirect comes back as `Done`, with the flash messages the action left (taken out of the session, since the island shows them).
- The CSRF token comes from `GET /_cf/csrf`, once per page, the first time an island calls an action. Pages stay free of per-visitor tokens, and other sites cannot read the answer. The call sends it in the `x-cf-csrf` header, with `x-cf-call: 1` to ask for JSON.
- `form_value(&event, "name")` reads a field of the form the event happened in, as it is now, typing done before the island started included.
- Put the island inside an `<ActionForm>` and the same page works without JavaScript: the form posts as usual, and the page passes `FormState`'s old input and errors to the island as props. `examples/hello` does this at `/rooms/{id}/book`, next to the plain form at `/rooms/{id}`.
- On a page that loads the islands script (any page with an island), every `<ActionForm>` is posted with `fetch` instead of navigating, whether or not an island calls an action. The answer is the page the plain post would have shown: after a redirect its address and flash message, after `Invalid` the same page with errors and old input, at the address you were on. Islands in the new page start. A submit an island handles itself is left alone, and anything the script cannot show (a network error, a non-HTML answer, `403`, `413`) is posted natively. Pages without an island, and browsers without JavaScript, post as plain forms.

Hydration finds the dynamic parts by the `<!--[-->` and `<!--]-->` comments the server writes around them inside islands (pages outside islands get none). If the HTML no longer matches, for example because the browser rewrote invalid nesting like a `<div>` in a `<p>`, the island logs an error to the console and stays static.

Set `COLDFORGE_SKIP_ISLANDS=1` to build without compiling the islands: pages still render them, they just do not hydrate. `COLDFORGE_WASM_OPT` names the `wasm-opt` to run (a path, for one not on `PATH`), and `COLDFORGE_WASM_OPT=off` skips it.

### Inspecting routes and catch-all links

Run `cargo run -p coldforge-cli -- routes examples/hello` to print the route table, including HTTP handlers, stable action URLs, and the `not_found.rs` and `error.rs` pages with the URLs each one covers (`not_found  /rooms/*  app/rooms/not_found.rs`). From an installed CLI inside a project, use `coldforge routes`; an optional directory argument selects another project.

A required `[...slug]` field remains `Vec<String>` for compatibility. Supply at least one non-empty segment when constructing its `Route` variant. An empty vector builds the base URL (for example `/docs`), which does **not** match the required catch-all and can answer 404. Use `[[...slug]]` when an empty path should match. This contract is also included in the generated field's Rust documentation.

## Workspace

| Crate | Purpose |
|---|---|
| `coldforge` | Facade crate, re-exports, prelude |
| `coldforge-router` | Scans `app/`, generates typed routes |
| `coldforge-macros` | `view!`, `#[page]`, `#[layout]`, `#[action]`, `#[island]` |
| `coldforge-view` | `View` type, HTML rendering, escaping, streaming |
| `coldforge-server` | Axum integration and request pipeline |
| `coldforge-island` | Islands runtime: signals, server rendering of islands, hydration |
| `coldforge-bridge` | npm islands: bundling and mounting React components (planned, M6) |
| `coldforge-cache` | Route and data cache, tags, revalidation (planned, M7) |
| `coldforge-cli` | `coldforge new / dev / build / start / routes` |

## Roadmap

| # | Milestone |
|---|---|
| M0 | Decisions and skeleton |
| M1 | Routing and SSR |
| M2 | Actions |
| M3 | Islands |
| M4 | Dev loop |
| M5 | Streaming and errors |
| M6 | npm bridge |
| M7 | Caching and static |
| M8 | Ship v0.1 |

Progress, what is left over and what comes next are in [ROADMAP.md](ROADMAP.md). The "done when" criteria for each milestone are in [PLAN.md](PLAN.md#6-milestones).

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
