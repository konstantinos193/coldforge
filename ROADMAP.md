# Roadmap

Where Coldforge is and what comes next. The design and the reasoning behind it live in [PLAN.md](PLAN.md); this file tracks progress against its milestones.

Last updated: 28/12/2026

| # | Milestone | Status |
|---|---|---|
| M0 | Decisions and skeleton | Done |
| M1 | Routing and SSR | Done ([#3](https://github.com/konstantinos193/coldforge/pull/3)) |
| M2 | Actions | Done ([#7](https://github.com/konstantinos193/coldforge/pull/7)) |
| M3 | Islands | Done for v0.1: signals, lists, actions, typed JS events, form opt-out; budget headroom open |
| M4 | Dev loop | Done: rebuild and reload ([#9](https://github.com/konstantinos193/coldforge/pull/9)), markup hot reload without recompiling |
| M5 | Streaming and errors | Done: `<Await>` (out of order or in order), `loading.rs`, error and not-found pages |
| M6 | npm bridge | Done for v0.1: `<JsIsland>`, esbuild and Preact, typed events to Rust islands, size report and budget; server rendering out of scope |
| M7 | Caching and static | Done for v0.1: page and data cache, tags, static pages with `params`, export to a folder, Redis across instances |
| M8 | Ship v0.1 | Done: 0.1.0 |
| M9 | Faster links | Done: 0.1.1 |
| M10 | Forms, part two | Done: 0.1.1 |
| M11 | Data, email and jobs | Done: 0.1.1 |
| M12 | Accounts | Done: 0.1.1; passkeys and OAuth open |
| M13 | Live pages | Done: 0.1.1 |
| M14 | Dev loop, part two | In progress: binaries and profile settings in 0.1.1, under a second open |

## Done

### M0: Decisions and skeleton

- Cargo workspace with the nine crates from the plan, edition 2024.
- CI on Linux, Windows and macOS: format, Clippy with warnings as errors, tests, docs, MSRV.
  - Faster since 14/12/2026: pull requests test on Linux only (every push to main still tests Linux, Windows and macOS), a change to Markdown alone skips the Rust jobs, and CI builds without incremental state and with line tables only as debug info.
- Project rules: CONTRIBUTING, GOVERNANCE, SECURITY, Code of Conduct, issue and pull request templates, CODEOWNERS, Dependabot.
- License: MIT OR Apache-2.0.
- MSRV: Rust 1.85, the first with edition 2024. Raised to 1.86 in M3: wasm-bindgen's post-processor needs it. Raised to 1.91 on 07/12/2026 to take every dependency at its latest stable release: notify 9 needs 1.91, and trybuild 1.0.126 and sha2 0.11.3 need 1.88. Let-chains are now allowed, and Clippy asks for them. Raised to 1.100, the latest stable, on 12/12/2026, with every dependency, GitHub Action and test tool moved to its latest release at the same time.
- Dependencies updated 07/12/2026: the RustCrypto 0.11 generation (sha2 0.11, hmac 0.13, chacha20poly1305 0.11) under CSRF tokens and sessions, toml 1, tower-http 0.7, base64 0.23, notify 9, trybuild 1.0.126. Tokens and session cookies from before the update still verify. Pre-releases (rustls 0.24.0-dev, multer 4.0.0-rc) stay out.
- Dependencies updated 12/12/2026: every requirement raised to the latest release (tokio 1.54, axum 0.8.9, syn 3.0.10 and the rest), rustls 0.23.49, trybuild 1.0.127, the lockfile refreshed, `actions/checkout` and `actions/setup-node` v7, Playwright 1.66. hyper-util stays at 0.1.21: 0.1.22 rewrote `server::conn::auto` to start as HTTP/1 and switch on the HTTP/2 preface, and on that path a 100 KiB header over TLS is answered `200` instead of `431` (`tls::tests::https_gets_the_same_header_size_limit_as_plain_http` fails). Move up once that is fixed upstream or worked around here.
- Dependencies updated 21/12/2026: tokio 1.55, tracing 0.1.45, notify 9.0.1, trybuild 1.0.128, hyper-util 0.1.22, Playwright 1.66.1 and the lockfile refreshed. hyper-util is no longer held back: since the security audit (#77) the HTTP/1 read buffer is half the header limit, so an oversized header over TLS gets its `431` on 0.1.22 too. matchit and walrus-macro stay where axum and walrus pin them.
- Dependencies updated 28/12/2026: the wasm-bindgen family 0.2.131 (walrus 0.29 with it), flate2 1.2, redis 1.8.6, tokio 1.55.1, syn 3.0.11, proc-macro2 1.0.113, both lockfiles refreshed, and Node 26 (LTS) instead of 22 in CI and in the Dockerfile `coldforge new --js` writes. Only `matchit` stays behind, pinned by axum. The MSRV stays 1.100: nothing needs more.
- `view!` syntax: JSX-like, parsed with `rstml`. Text goes in string literals (`<p>"Hello"</p>`) so whitespace and punctuation survive on stable Rust.

### M1: Routing and SSR

Done when: `examples/hello` serves nested layouts and dynamic pages from `app/`, and the typed `Route` enum works.

Merged on 02/12/2026 in [#3](https://github.com/konstantinos193/coldforge/pull/3). CI green on Linux, Windows and macOS, and on the 1.85 MSRV.

- **Router codegen** (`coldforge-router`). `build.rs` calls `coldforge::build()`, which scans `app/` and generates the `Route` enum and the Axum router.
  - Folders: `rooms`, `[id]`, `[...slug]`, `[[...slug]]`, `(group)`, `_private`.
  - Files: `page.rs`, `layout.rs`, and `route.rs` for plain handlers (`get`, `post` and the other methods).
  - `Route` fields are typed from the page's `Path<T>` extractor: `Path<u32>` gives `Route::RoomsId { id: u32 }`.
  - Build errors name the files involved: two pages on one URL, different parameter names at one position, a bad folder name, `page.rs` next to `route.rs`, a missing `#[page]`.
  - The generated file is rewritten only when it changes, so an unchanged `app/` does not recompile.
- **Macros** (`coldforge-macros`). `view!`, `#[page]`, `#[layout]` and `#[component]`. Static markup is escaped and merged at compile time. Type errors point at the user's expression.
- **Rendering** (`coldforge-view`). `View` with slots. Everything is escaped unless it goes through `Html::trusted`. `true` and `false` attributes add or drop the attribute.
- **Request pipeline** (`coldforge-server`). Every layout and the page of a route run **concurrently**, then compose from the inside out. `Error` and `Result`: any error becomes a 500 without leaking its cause. `serve()` reads `HOST` and `PORT` and shuts down gracefully.
- **Example**: `examples/hello` (`cargo run -p hello`, then <http://127.0.0.1:3000>).
- **Tests**: 52, including a barrier test that hangs if layouts and pages ever run one after the other.

### M2: Actions

Done when: a form posts, validates, shows field errors, redirects, works with JS off, and CSRF is enforced.

Steps 1 and 2 merged in [#5](https://github.com/konstantinos193/coldforge/pull/5) and [#6](https://github.com/konstantinos193/coldforge/pull/6); steps 3 to 6 in [#7](https://github.com/konstantinos193/coldforge/pull/7) on 02/12/2026. `examples/hello` shows all of it: open `/rooms/1` and send the booking form.

- [x] `#[action]`: a POST endpoint at `/_cf/action/<stable-hash>`, with serde types for its input ([#5](https://github.com/konstantinos193/coldforge/pull/5)).
  - `#[action] async fn sign(...)` makes `sign` a unit struct: `sign::PATH` is the URL, `sign::call(...)` runs the function, and `action={sign}` renders the URL in markup.
  - The hash is FNV-1a of the name only, so moving an action to another file keeps its URL. It is pinned by a test.
  - Arguments are Axum extractors; a body extractor like `Form<T>` goes last.
  - Actions live in `page.rs`, `layout.rs`, `route.rs` or a new `actions.rs`, and are re-exported as `crate::actions::<name>`. Two actions with one name fail the build, naming both files.
- [x] Typed redirects: `Redirect::to(Route::Booking { id })` ([#6](https://github.com/konstantinos193/coldforge/pull/6)).
  - `Redirect::to` takes only the generated `Route`, so a typo does not compile and a redirect cannot leave the site by accident. Passing a string says to use `Redirect::to_url`.
  - `to` and `to_url` answer `303 See Other`, so a reload after a form post does not post again. `Redirect::permanent` answers `308`.
  - A `to_url` that is not a valid header value answers `500`, never a split header.
- [x] `<ActionForm>`: a real `<form method="post">` that works without JavaScript.
  - `<ActionForm action={sign}>` renders `<form method="post" action="/_cf/action/<hash>">` around its children, plus two hidden fields filled in per request: the CSRF token and the page's own URL (`_cf_page`).
  - `action` takes only an `#[action]`: a URL string does not compile.
- [x] CSRF: a signed double-submit token, on for every action, with no switch to turn it off.
  - The token is 32 random bytes plus their HMAC-SHA256 under `COLDFORGE_SECRET` (at least 32 characters). It sits in an `HttpOnly`, `SameSite=Lax` cookie (`Secure` behind HTTPS) and in the form; both must match and be signed by the server. A cookie planted from a sibling subdomain fails the signature.
  - A post that the browser marks `Sec-Fetch-Site: cross-site` or `same-site` is refused even with a valid token (`same-origin`, `none` and a missing header pass).
  - Over HTTPS the cookie is `__Host-cf_csrf` (see "Ready for a first app"); plain HTTP in development keeps `cf_csrf`.
  - Scripts send the token in an `x-cf-csrf` header. Webhooks and other cross-site callers belong in `route.rs`, not in actions.
  - Pages that render a form can set the cookie and receive `Cache-Control: private, no-store`.
  - Development uses a random key per process when `COLDFORGE_SECRET` is absent. Production requires the secret at startup.
  - The `_cf_` fields are taken out before the action reads the form, so `#[serde(deny_unknown_fields)]` works.
- [x] Validation errors return to the same page with field errors and the old input.
  - An action returns `Invalid` (directly, or `invalid.check()?` through `Error`). The page the form came from renders again, layouts and all, with status `422`.
  - The page reads errors and old input with the `FormState<sign>` extractor: `form.error("name")`, `form.old("name")`, `form.message()`. It is typed by the action, so two forms on one page never mix their errors.
  - The re-render happens in the same request, so the old input never goes into a cookie or session. Outside a form post, `Invalid` answers `422` with one error per line.
- [x] After an action: `Redirect::to(route)`, or `Redirect::back()` to the page the form was on, which renders again with fresh data.
  - `_cf_page` is accepted only as a local path (not `//host`, `/\host` or a full URL), so it cannot make an open redirect. Anything else falls back to `/`.
- **Tests**: a no-JavaScript "browser" in the pipeline tests reads each form's method, action and hidden fields from the HTML, keeps the cookie, and posts. Seven forged or cross-site posts are each refused with `403`. The `hello` acceptance test walks the booking form from bad input to redirect.

## Left over from M1

These follow-ups are now implemented. Usage and contracts are in README's routing and rendering conventions.

- [x] Compile-fail tests (`trybuild`) for macro error messages and spans. Eleven failing fixtures cover attribute arguments, page/layout/action/component signatures, component props and defaults, markup, rendering types and return types, plus a passing fixture for all five macros. Invalid page, layout and action return types point at the declared return type rather than the macro attribute.
- [x] `metadata()` and head management (plan 5.3). Sync/async metadata functions accept request-parts extractors and return `Metadata` or `Result<Metadata>`. Titles, canonical URLs, named meta and Open Graph tags merge from layouts to the page and render escaped through `<Head />`.
- [x] Static files from `public/`, gzip compression, weak SHA-256 ETags with conditional GET/HEAD, generated request IDs and `tracing` spans labelled with route templates (plan 5.4). Public assets are embedded at build time; hidden files are omitted and symlinks rejected. Cookie-setting and private responses are not compressed.
- [x] `app/middleware.rs` runs before matching every external request, including actions, assets and 404s, with support for `State` and request-parts extractors, early responses and URI rewrites (plan 5.4, step 1).
- [x] Optional component props with `#[prop(optional)]` or `#[prop(default = expression)]`, typed props spreads and escaped HTML attribute collections in `view!`. Required props remain compile-time checked.
- [x] Import `_components/` folders without manual module declarations, under `crate::_components`, following the app folder hierarchy. Namespace collisions are build errors.
- [x] `coldforge routes [project-directory]` prints pages, handlers and stable action URLs using `coldforge_router::scan`.
- [x] Documented the empty required catch-all contract in README and generated field docs, with an acceptance test: `Vec<String>` stays compatible, but `[...slug]` requires at least one non-empty segment to match; use `[[...slug]]` for an empty path.

## Left over from M2

- [x] `<ActionForm>` accepts optional `class`, `id` and an `attributes` collection. Its method, action and encoding remain reserved, so styling cannot change the POST/CSRF protocol.
- [x] `<ActionForm action="/x">` with a string literal failed with "type annotations needed" instead of "`&str` is not an action", because `view!` passes literal props through `Into::into`. `view!` now passes a string given to `ActionForm`'s `action` as written, so it gets the same message as `action={url}`, on the literal (`tests/ui/fail/action_form_url.rs`).
- [x] A misplaced extractor is reported on the argument: a body extractor (`Form`, `Json`, `Multipart`, `Bytes`, `String`, `Request`...) that is not an action's last argument, and any body extractor in a page or layout, which answer GET (`tests/ui/fail/misplaced_extractor.rs`).
- [x] An `#[action]` outside `app/` no longer compiles and answers 404 when posted. The generated router implements `Mounted` for every action it finds in `app/`, and `#[action]` asserts it, so an action anywhere else fails the build with an error on its name that says actions belong in `page.rs`, `layout.rs`, `route.rs` or `actions.rs` under `app/`. Tests that define actions outside an app implement `coldforge::__private::Mounted` for them by hand.
- [x] A form whose body `Form<T>` cannot parse (a missing field) answers Axum's plain `422` text instead of showing the form again. Fixed by Coldforge's own `Form` (see "Ready for a first app").
- [x] Multipart forms (file uploads) are not read by the CSRF check: they must send the token in the `x-cf-csrf` header for now. Fixed (see "Ready for a first app").
- [x] After a failed post the address bar no longer shows `/_cf/action/<hash>`: post, redirect, get. The action keeps the post (old input and errors) in the session and answers `303` to the form's page, whose next `GET` takes it out and renders with it, as `422`. A post too large for the session cookie (about 2.6 KB with the rest of the session; 64 KB with a `SessionStore`) is rendered in the response as before.
- [x] Two tabs opened at the same moment on a first visit each get a token, and the other tab's cookie wins. A post whose token this server signed but is no longer the browser's, sent `Sec-Fetch-Site: same-origin`, runs nothing and comes back as its page with what was typed and the current token, so sending it again works. Without that header it is still a plain `403`.

## Ready for a first app

What a server-rendered app with sign-in and forms needs before anyone builds one on Coldforge. Done ahead of M3, M6 and M7, which such an app can live without.

- [x] Sessions: `Session` in pages, layouts, actions, handlers and middleware, with typed values, flash messages and `clear` for signing out. Usage is in README's "Sessions".
  - Kept in the `cf_session` cookie, encrypted with XChaCha20-Poly1305 under a key derived from `COLDFORGE_SECRET` (HMAC, so it never equals the CSRF key). No store to run; every instance with the secret reads it.
  - Loaded once per request by the generated router, before `middleware.rs`; written back only when it changed. A form re-rendered after `Invalid` sees the action's session.
  - Lasts 14 days after the last write, renewed when used after half of that. Over 4000 bytes as a cookie answers `500` rather than dropping data.
  - Responses that use it receive `Cache-Control: private, no-store` and skip compression.
  - `examples/hello` flashes a note after a booking request; the acceptance test checks it shows once.
- [x] A form whose `Form<T>` cannot parse shows the form again with errors, not Axum's plain `422`.
  - `coldforge::Form` (now the one in the prelude) reads the body like Axum's, but a missing field answers `Invalid` with "Fill in this field." on that field, a value of the wrong type "Enter a valid value.", and a field the type denies a message about the whole form. The action runner then renders the page again, as for any `Invalid`.
  - Field paths come from `serde_path_to_error`. Only the first problem is reported, in generic words: take fields as `String` and check them for your own wording.
  - On `GET` and `HEAD` it reads the query string; other methods need a urlencoded body, else `415`.
- [x] Multipart forms (file uploads) carry the CSRF token in the form body.
  - `<ActionForm action={upload} files={true}>` renders `enctype="multipart/form-data"`; the hidden fields come first, as in any `ActionForm`.
  - The action runner reads the whole upload (at most `UPLOAD_LIMIT`, 10 MiB, else `413`), takes the token and the page from it, and keeps the text fields as old input, so `Invalid` shows the form again with them filled in.
  - The action reads the fields with `coldforge::Multipart` (built on `multer`), which skips Coldforge's `_cf_` fields. Files are held in memory; streaming large uploads to disk is for later.
  - The limit is configurable: `max_upload_bytes` under `[server]` in `coldforge.toml`, or `COLDFORGE_MAX_UPLOAD_BYTES`, 10 MiB by default. A per-action limit can come later.
- [x] Stylesheets: global CSS from `styles/`, served under a content hash with a year-long cache.
  - Every `.css` file under `styles/` (hidden files skipped, symlinks refused) is joined in path order into one file at `/_cf/styles.<hash>.css`, embedded in the binary, with `Cache-Control: public, max-age=31536000, immutable`. Name files `00-reset.css`, `10-layout.css` to order them.
  - `<Head />` links it on every page, error and not-found pages and forms shown again included. `Metadata::stylesheet(href)` adds more; stylesheets add up from layouts to the page, each linked once.
  - `coldforge new` writes `styles/app.css` instead of a hand-linked `public/styles.css`, and `coldforge dev` watches `styles/`.
- [x] HTTPS with post-quantum key exchange, behind the `tls` feature.
  - With `COLDFORGE_TLS_CERT` and `COLDFORGE_TLS_KEY` (PEM files), `serve()` answers HTTPS through rustls and aws-lc-rs. It accepts hybrid X25519MLKEM768 (ML-KEM, FIPS 203) and SECP256R1MLKEM768, and falls back to X25519 and the NIST curves. The group list is pinned in `coldforge_server::tls::KX_GROUPS`, so a rustls upgrade cannot drop the hybrids.
  - TLS 1.3 follows the client's order of groups, so the server cannot force the hybrid; browsers list it first and get it. A test checks that a client offering only X25519MLKEM768 connects, and that OpenSSL 4.1 negotiates it against `examples/hello`.
  - HTTP/2 and HTTP/1.1 through ALPN. The handshake times out after 10 s. Ctrl+C or SIGTERM finishes open requests, as without TLS.
  - Requests from the TLS listener carry a private marker, so cookies get `Secure` over HTTP/1.1 too, whose request line has no scheme.
  - Only one variable set, or both set in a build without the feature, stops the server with an error rather than serving plain HTTP.
  - README's "HTTPS and post-quantum key exchange" also covers the proxy setup (Caddy, nginx with OpenSSL 3.5+).
  - Reviewed 04/12/2026, after RFC 10024 (August 2026) and Anthropic's lattice papers (30/11/2026), whose quantum attack on module lattices the CIRG judged far from practical against ML-KEM. Its advice (keep migrating, use hybrids, the highest level available) matches this setup. A test now checks that a client offering only pure ML-KEM-768 or ML-KEM-1024 is refused. The website's [Post-quantum HTTPS](https://coldforge.app/docs/encryption) page explains it all for users.
- [x] Hardening from real attack traffic. 14 days of Traefik logs from six production servers (about 4.1 million requests, 20/11 to 04/12/2026) show what scanners go after: `.env`, `.git` and backups (about 105,000 requests), PHP and WordPress, Next.js internals (`/_next/image`, server-action posts), debug endpoints (`/actuator`, `/debug/pprof`, `/server-status`), path traversal, junk methods, and lately AI tool credentials (`/.claude/.credentials.json`, `/.cursor/mcp.json`).
  - `serve()` drives connections itself, plain HTTP and post-quantum HTTPS through the same loop (`coldforge_server::conn`): the first request must start, and every request's headers must arrive, within 10 s (slowloris); heads over 64 KiB get `431`; at most 10,000 connections are open at once. HTTP/2 over TLS: 100 streams per connection, the same header limit, Rapid Reset (CVE-2023-44487) caps, keep-alive pings. Found while testing: the HTTP/1-or-2 detection waited for the first byte with no limit, so a silent connection held its slot for good.
  - Connections close gracefully (07/12/2026): the socket sends its FIN, then reads and discards what the client still sends, for at most 2 s and 1 MiB, before closing, and keeps its connection slot until then. Closing with unread bytes sent a reset, and Windows clients lost the answer they had already received: `431` for oversized headers, or any answer sent before the whole request was read. Found when the `431` test failed in CI on Windows (about 1 run in 25 under load).
  - Security headers on every response, 404s and 429s included, each only when the app has not set its own: a `Content-Security-Policy` on HTML with a fresh 128-bit nonce per request (`CspNonce` extractor; the dev reload script carries it), `nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy`, `Cross-Origin-Opener-Policy`, `Permissions-Policy`, and `Strict-Transport-Security` over HTTPS (direct TLS or a proxy saying so).
  - Actions are rate limited per client: a burst of 20, then one per second, `429` with `Retry-After` before the body is read. IPv6 counts per `/64`; the table is capped at 100,000 clients and never locks visitors out when full.
  - `ClientIp` extractor. `X-Forwarded-For` is believed only from `COLDFORGE_TRUSTED_PROXIES` (IPs and CIDR ranges, read from the right); a malformed value stops `serve()` at startup.
  - Form bodies must arrive within 30 s and uploads within 120 s, else `408`.
  - The build fails when `public/` holds what looks like a secret, key, database, backup or repository (`.env*`, `.git`, `*.pem`, `*.key`, `*.sql`, `*.sqlite`, `*.bak`, `*~`, `id_rsa`, `credentials.json` and the like), naming the file. `public/.well-known/` is now served (it was skipped with every other dotfile, which broke `security.txt`).
  - `tests/pipeline/tests/attacks.rs` replays 310 probe paths from those logs (`attack-corpus.txt`, paths only) with GET, HEAD and POST, plus injection payloads, junk methods and forged actions: nothing served, nothing above `405`, nothing leaked, every answer with the headers.
  - [x] A failed action no longer renders a page around `app/middleware.rs` (the Next.js CVE-2025-29927 class): the page re-rendered for `Invalid` runs through the middleware like any request, and a redirect, `401` or `403` from it is the action's answer. Test: `a_failed_action_does_not_render_a_page_middleware_protects`.
  - [x] `Redirect::to` and `Redirect::permanent` collapse leading `/`, `\` and tab or line break runs to one `/`, so a `Route` with an empty first segment cannot give `//host` (the CVE-2020-15242 class). Test: `a_typed_route_redirect_never_leaves_the_site`.
  - [x] Audit: a dynamic `href`, `src`, `action`, `formaction`, `xlink:href`, `poster` or `data` value that starts with `javascript:` or `vbscript:` (or `data:` in a navigation attribute) is written as `about:blank#blocked`; test `a_javascript_url_never_reaches_an_href` and unit tests in `coldforge-view`.
  - [x] Audit: `view!` refuses dynamic content (`{expr}`) and elements inside `<script>` and `<style>` at compile time, pointing at the expression; compile-fail test `crates/coldforge/tests/ui/fail/script_dynamic.rs` (it replaces the audit test `text_put_inside_a_script_element_runs_as_code`, which could only show the problem at runtime).
  - [x] Audit: an `image/svg+xml` file from `public/` is served with `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox`, so opening it directly cannot run script on the site's origin; test `svg_files_cannot_run_script_on_the_sites_origin`.
  - [x] Audit: every answer with a status of 400 or more gets `Cache-Control: no-store` when the app set no `Cache-Control` of its own (the panic path already did); test `errors_are_never_cached` and a unit test in `headers.rs`.
- [x] Cookie tossing closed (CVE-2026-27978 class), tested by `a_sibling_subdomain_cannot_post_with_a_token_it_planted` in `tests/security`.
  - A signed token proves the server minted it, not for which browser, so a sibling subdomain could plant an attacker's own token as the victim's cookie and post it in the form. Actions and `GET /_cf/csrf` now refuse `Sec-Fetch-Site: same-site` as well as `cross-site`.
  - Over HTTPS the CSRF cookie is `__Host-cf_csrf` and the session cookie `__Host-cf_session` (browsers accept the prefix only with `Secure`, `Path=/` and no `Domain`, so a sibling cannot set or overwrite them). Reading takes only the cookie that matches how the request arrived, never the plain name over HTTPS. Plain HTTP in development keeps `cf_csrf` and `cf_session`. The choice follows `secure_cookies`: production, TLS from `serve()`, or a proxy saying `https`.
  - One-time effect on upgrade over HTTPS: a visitor with the old plain cookies gets a fresh CSRF token on the next page view, a form left open across the deploy is refused once (reload it), and sessions end once (signed out, flash messages lost). Sealed session values are unchanged, so rolling back works.
- [x] Rate limits configurable per app: `[rate_limit]` in `coldforge.toml` (`action_burst`, `action_per_second`, `handler_burst`, `handler_per_second`) or `COLDFORGE_ACTION_*` and `COLDFORGE_HANDLER_*`. A burst of 0 is off. `route.rs` handlers get their own bucket, off by default, through a `route_layer` on every handler route.
- [x] HTTP/2 idle timeout (13/12/2026): a client that sent one request over HTTP/2 and stayed connected kept its slot for as long as it answered keep-alive pings, and the plain port accepted HTTP/2 without TLS (h2c) the same way. The plain port is now HTTP/1.1 only; over TLS, a connection with no request in flight for 10 s (the HTTP/1 idle limit) gets a GOAWAY and closes. Tests: `tls::tests::an_idle_http2_connection_is_closed_but_a_busy_one_is_not`, `conn::tests::the_plain_port_does_not_speak_cleartext_http2`, and the wire suite in `tests/security`.
- [x] `coldforge dev` reload stream (13/12/2026): with `HOST=0.0.0.0` it accepted an `Origin` from any IP address, public ones included (the CVE-2025-48068 class), so a public page could read compile errors quoting source code. It now accepts loopback, the bound address and, when listening everywhere, private network addresses only (RFC 1918, link-local, unique-local IPv6), never public IPs or other host names.
- [x] Tailwind through its standalone CLI (#22).
  - A `.css` file in `styles/` that imports Tailwind (`@import "tailwindcss"`, or `@tailwind` directives) is compiled by the `tailwindcss` binary at build time, run from the project root with `--input`, `--output` and, in release builds, `--minify`. Its output takes the file's place in the bundle and is hashed like the rest.
  - The binary is found through `COLDFORGE_TAILWIND`, then `[styles] tailwind` in `coldforge.toml`, then `PATH`. Coldforge never downloads it (supply chain, offline builds); a missing binary fails the build with where to get it. Projects without a Tailwind stylesheet do not need it.
  - `src/` and `coldforge.toml` are build inputs when Tailwind is used, and `coldforge dev` watches `coldforge.toml` too.
- [x] Content hashes for files in `public/`: every file is also served at `/<name>.<hash>.<ext>` (the first 16 hex digits of its SHA-256) with a year-long immutable cache. `asset!("/images/card.png")` gives that URL and refuses missing files, `..` and hidden paths at compile time. The plain URL keeps revalidating.
- [x] Config and deploy basics: `coldforge.toml` plus environment, production concurrency and handler deadlines, `/_cf/health` liveness, a bounded shutdown wait, and a distroless `Dockerfile` from `coldforge new`.
- [x] A database pattern: `coldforge new --db sqlite` writes a project with sqlx (`=0.9.1`, runtime-checked queries so no `DATABASE_URL` is needed to build), a `migrations/` folder embedded with `sqlx::migrate!` and run at startup, the pool in `AppState`, a page that reads a table and an `#[action]` that writes it with bound parameters, `data/` ignored by git and Docker, and a `/data` volume in the Dockerfile.
- [x] Sessions: `session.renew()` on sign-in rotates the CSRF token (forms rendered after it use the new one) and, with a store, moves the session to a new id and deletes the old record (session fixation). `SessionStore` with `MemoryStore`: the cookie carries only a sealed random id, `Sessions::revoke(id)` ends a session, and a session can pass 4 KB. A cookie session from before the store moves into it when next written.
- [x] HTTPS: certificates reload without a restart. `tls::Certificates` resolves every handshake from a swappable pair, read again when the files change (checked every 60 s) and on `SIGHUP`; a half-written renewal (key and certificate that do not fit) is logged and the current pair kept. Open connections keep theirs.
- [ ] Accept the hybrid `SecP384r1MLKEM1024` (RFC 10024) once rustls offers it, for clients that want ML-KEM's highest level, as the CIRG advises. rustls 0.23.48 has ML-KEM-1024 only without the classical half.

- [x] Issue sweep, #49 to #75 (14/12/2026): 26 issues fixed in one pull request.
  - `coldforge new` refuses Rust keywords as names (`gen`, `async`; #49) and `--git` with `--coldforge-path` in either order (#50), before writing anything. Every command answers `--help` and `-h` (#51).
  - `coldforge dev` watches the project folder itself, so a `public/`, `styles/`, `migrations/` or `coldforge.toml` created while it runs is seen and then watched (#52, #70). The SQLite scaffold's `build.rs` tracks `migrations/` (#53). A port change in `coldforge.toml` moves the app and its readiness check; a bad or taken address keeps the app running, and a host change asks for a restart (#68).
  - The build script watches `public/`, `styles/` and `coldforge.toml` only when they exist (a missing watched path made every `cargo check` rerun it, #75); `dev`, `build` and `start` pass `COLDFORGE_LAYOUT` so creating one reruns it. Under plain `cargo build`, touch `app/` once after creating one.
  - `dev`, `build` and `start` take `--bin <name>` and honour `default-run`; with neither, the error lists the binaries (#65).
  - Islands: `<textarea>{value}</textarea>` writes plain text on the server and binds the `value` property in the browser; mixing text and a value is a compile error (#55). An optional `value`, `checked` or `selected` that becomes `None` clears the property too (#56). Rows written straight inside `<table>` get the `<tbody>` the browser adds, in all three render paths (#57).
  - Islands script: a click on an SVG icon is replayed on its HTML element (#54); a failed wasm load is forgotten, so the next interaction retries, and the held click is replayed natively (#67). Enhanced forms: each form has its own busy state (`aria-busy`), the last form submitted wins (#66), and the destination's title, description, canonical, Open Graph tags and stylesheets replace the old page's, new stylesheets loaded before the body swaps (#60).
  - Island props: `i128` and `u128` read back exactly past 64 bits (#72), and `bool`, `i128` and `u128` map keys hydrate (#73).
  - Styles: comments no longer count as Tailwind directives (#58); relative `url(...)`s are rewritten from `styles/` as the site root (#59); leading `@import`s from every file move to the top of the bundle, and a relative one is a build error (#61).
  - Router: `app/self/page.rs` is `Route::SelfPage` (#62); a `route.rs` method under `#[cfg]` is mounted under the same condition, and `coldforge routes` shows the condition (#71).
  - JavaScript modules: the relative-import check reads tokens, so comments and strings that mention `import "./x"` pass (#74). `[profile.cfislands]` keys the app sets win over Coldforge's defaults (#64).
  - `public/` files answer a single `Range: bytes=` with `206`, `416` past the end, the whole file for several ranges or with `If-Range`, and never compress a part (#69).
  - Browser tests `fields.mjs` (`/counter/fields`) and `notes.mjs` (`/notes`) cover the island and form fixes, in CI.
- [x] Issue sweep, #84 to #99 (18/12/2026): 16 issues fixed in one pull request.
  - Enhanced `<ActionForm>`: stylesheets both pages share follow the destination's order (#84); a field named `action`, `enctype` or `matches` no longer shadows the form's own properties, and a submitter's `formaction` and `formenctype` count (#85); a form or button aimed at another tab or frame (`target`, `formtarget`, `<base target>`) is left to the browser (#98); the destination's `lang` and `dir` replace the page's, or go when it has none (#97).
  - Islands script: a page swap disposes the islands it removes: `mount` runs each island in a scope of its own and returns the function that disposes it, so effects, listeners and `on_cleanup` callbacks go with it (#89). A Ctrl/Cmd/Shift/Alt-click on a link in a loading island is left to the browser (#93). A "visible" island whose load failed starts when the wasm loads for another island, or when it comes into view again, with no retry loop while it stays in view (#92).
  - `#[island]` names are ASCII, with a spanned error for others: the islands script finds islands by export name (#94).
  - Keyed lists: `each_item(items, key, |item: Signal<T>| ...)` gives each row its item as a signal, which a kept row gets the new item through, so an edited item shows its new data and the row keeps its state (#91). `each` is unchanged, and its docs point to `each_item`.
  - Streaming: a block whose future is ready on its first poll and renders an island loads the islands script (#87); blocks inside a fallback stop when that fallback is replaced, so a discarded spinner no longer holds the response open (#95); a panicking block renders nothing on the whole-page path too (the page cache, no nonce), not only when streaming (#96).
  - `loading.rs` renders alongside the layouts and metadata instead of with them: a page that is ready is sent at once, and the loading view, if still rendering, is dropped (#86).
  - Page cache: a background render that answers 404 or 410 drops the stored page; any other failure keeps the stale copy, and the next request tries again (#99).
  - `coldforge dev` waits for the app to answer `GET /_cf/health`, not only for its port to take connections, so it no longer reports ready while static pages are still prerendering (#90).
  - Styles: an `@layer` statement before a leading `@import` moves with it, in order, so hoisting imports keeps the layer order (#88).
  - `boot.mjs` tests the islands script on pages it serves itself, with a stand-in for the wasm that can be slowed down or made to fail, and needs no app; it runs in CI. `list.mjs` covers an edited item under the same key.

- [x] Issue sweep, #107 to #119 (21/12/2026): 13 issues fixed in one pull request, most of them in the npm bridge.
  - CSS a component imports is loaded: esbuild writes it apart and nothing linked it. The loader has a list of each component's stylesheets, links them before the component mounts (a stylesheet that fails to load is a failed mount), shares files between components, and links them again after a page swap (#107). The CSS counts in the size report and the budget.
  - A failed component gets another try when any other mounts, and a "visible" one when it comes back into view, with no retry loop while it stays there (#108).
  - Mounting a component unmounts the ones inside the fallback it replaces, and one still loading there never mounts (#109).
  - A component that throws on its first render keeps the fallback, the very nodes the server sent, and can mount later. React renders after `render()` returns, so a small error boundary says whether the first render worked (#118).
  - Found on the way: `framework = "react"` never mounted anything, and `"package:Export"` failed for a CommonJS package. esbuild gives such a module's exports under `default` to a dynamic `import()`; the loader looks there too.
  - `<coldforge::JsIsland ...>` is bundled like `<JsIsland ...>` (#110).
  - `coldforge build --prerender` into the same folder replaces the last export, through a list of its files in `.coldforge-export.json`; other files stay (#111). Two outputs for one path, or a file where a page needs a folder, stop it before anything is written, naming both (#112).
  - `coldforge dev`: a markup edit with a class the last build did not see rebuilds an app with Tailwind (#113); components and their imports are watched wherever they are, from the bundle's own list of inputs (#114); every lockfile the build reads is watched, from one shared list (#115).
  - The npm size report goes when the last `<JsIsland>` does, or when bundling is skipped (#116). On Windows it is now printed at all: cargo writes the package's path there as `/C:/app`.
  - Redis keeps pages per build, keyed by a digest of the running executable, so a release never serves the last one's HTML with stylesheets it no longer has (#117).
  - `params` functions may take `State<T>` and return a `Result`; the generated router calls them with the app's state, and an export names the route and the error (#119).
  - `js-loader.mjs` runs the loader in Chromium with Preact and with React, and needs no app; it runs in CI.
- [x] Issue sweep, #125 to #136 (28/12/2026): 11 issues fixed.
  - Islands script: a "visible" island inside a `display: contents` wrapper is watched through the boxes its content does have, and one with nothing to watch starts at once (#127). A page swap takes only streamed templates (`cf-r` and a number), so an app's own `<template id="cf-row">` stays (#128).
  - Islands with `inline_js` or JavaScript snippets start: the hashed URL replaces a module's name only where it is imported, and the key of the wasm import object keeps the name the wasm asks for (#125).
  - Streaming: a page that ends with an `<Await>` block loads the scripts its islands need, in order too (#129); an island left in a fallback past the deadline gets its loader (#135); in order, a block that finished behind one that did not is still sent (#130).
  - The dev indicator comes back after an enhanced form swaps the page (#131).
  - `emit` is a reserved prop of `<JsIsland>`: a prop with that name no longer replaces the event dispatcher, and the console says which component passed it (#134).
  - Static export: files in `public/` keep the name they have on disk, so `sale%20today.txt` is not decoded into another file (#132). Pages belong to their own router, so two apps in one process each export their own (#133).
  - Page cache: a render that started before a markup hot reload is not kept (#136).
  - `boot.mjs` and `js-loader.mjs` cover the script fixes; `tests/pipeline/tests/two_apps.rs` runs two apps in one process.

## Later milestones

### M3: Islands

Step 1 is the milestone's "done when": a counter island hydrates on a server page, under budget. `examples/hello` shows it at `/counter`; usage is in README's "Islands".

- [x] Reactive core: our own, in `coldforge-island` (step 1). `reactive_graph` is built for multi-threaded SSR (`Arc`, `RwLock`, an async spawner), which costs wasm size and ties the API to Leptos releases. Islands need neither: the browser runs them on one thread, and the server renders each once.
  - `signal`, `memo` (wakes dependents only when its value changes) and `effect`, as `Copy` handles into a thread-local arena. Changes run dependents from a queue in creation order, and a memo read while out of date recomputes first, so effects never see a stale memo and a diamond runs its effect once.
  - A rerun drops what the last run created; on the server each island renders inside a scope freed afterwards. Effects do not run on the server.
- [x] `#[island]` (step 1): a component whose props derive `Serialize + Deserialize`. On the server it renders inside `<cf-island data-cf="Name" data-props="{json}" style="display:contents">`; compiled to wasm it hydrates that element, and exports `__cf_island_Name` for the islands script.
  - No children (they cannot travel as JSON), no generics, no `async`.
- [x] Hydration without rendering again (step 1). `view!` compiles to both: HTML on the server, and in wasm code that steps over static nodes and binds the dynamic ones.
  - Inside islands every dynamic part (and each list item) is wrapped in `<!--[-->` / `<!--]-->`, so it can be found even where its text merged with its neighbours. Pages outside islands get no markers.
  - `{signal}`, `{memo}` and `{move || ...}` are reactive text; attribute values written the same way are reactive attributes (`value`, `checked`, `selected` set as properties). `on:event={handler}` attaches a listener, type-checked on the server too. Everything else renders once.
  - Values are evaluated where they are written, as on the server, and static ones are dropped at once, so an island can render `{name.as_str()}`.
  - A mismatch (invalid nesting the browser rewrote) logs to the console and leaves the island static.
- [x] Build (step 1): the app's `islands/` crate is a crate of its own, so server code cannot reach the browser. `coldforge::build()` (feature `build-islands`) compiles it with a nested `cargo rustc --crate-type cdylib --target wasm32-unknown-unknown` in its own target directory, runs wasm-bindgen as a library, and embeds the wasm and the script under content hashes. No CLI to install, no Node.
  - Profile `cfislands`, set through the environment: `opt-level = "z"`, `panic = "abort"`, fat LTO in release builds only.
  - Every source the wasm was built from (per its dep-info file) is reported to cargo, so editing an island or the runtime rebuilds it, and nothing else does.
  - Only pages that render an island load the script, in `<Head />`, or at the end of the page without one. `COLDFORGE_SKIP_ISLANDS=1` skips the wasm build.
- [x] Budget: the hello counter is 37.5 KB gzipped in a release build (33.7 KB wasm, 3.8 KB script), without `wasm-opt`. A release-only test fails over 60 KB.
  - With actions from islands and the booking island, hello's shared bundle reached 58.8 KB (53.0 KB wasm, 5.9 KB script), which "Smaller wasm" below brought down to 45.5 KB, or 38.8 KB with `wasm-opt`.
- [x] Tests: the runtime's reactivity and server rendering; markers only inside islands; the hello page's HTML, script and wasm; and a Playwright check in CI that the counter hydrates in Chromium, keeps the server's nodes, and reacts.
- [x] Load on visible, on idle or on interaction: `#[island(load = "visible" | "idle" | "interaction")]`, `"now"` by default. Usage is in README's "Islands"; `examples/hello` shows it at `/counter/lazy`.
  - The server writes `data-load` on the `<cf-island>`. The islands script fetches the wasm once, when the first island is due, so a page whose islands all wait downloads none of it until then.
  - `"visible"` watches the island's child elements (the wrapper is `display: contents` and has no box), 200 px ahead of the viewport. `"idle"` uses `requestIdleCallback` with a 2 s timeout.
  - `"interaction"` starts on `pointerover`, `focusin` or `touchstart`. A click before hydration is held and replayed with `element.click()` afterwards, so the first press counts once.
  - Tested in Chromium (`tests/browser/lazy.mjs`, in CI): no wasm request until an island is due, the replayed click counts once, an island the user has not reached stays static, and an `"idle"` island (`/counter/idle`) starts with no interaction.
- [x] Reactive structure: a `{move || ...}` that returns a view (show and hide), and keyed lists.
  - The closure may return text, numbers, a view, or an `Option` or `Vec` of those. When it runs again, what it showed is removed with the signals, effects and listeners it created, and the new view is created in its place.
  - `{each(items, key, view)}` keeps a list in step with a signal: rows are matched by key, so a row that stays keeps its nodes and state (a ticked box, typed text, focus) and is moved into place; new keys get new rows and gone keys are removed with their signals. `on_cleanup(f)` runs when the owning effect reruns or its part goes.
  - Views made in the browser carry their static markup from `view!` and are bound the way hydration binds the server's HTML, so the wasm holds no HTML rendering code.
  - Tested: server rendering of list rows as parts (`examples/hello/tests/islands.rs`), the islands budget, and in Chromium on `/counter/list` (`tests/browser/list.mjs`, in CI): rows added, removed and moved keep their nodes and state, and a part that shows a view hides it and creates it again with working events.
- [x] Actions from islands: `ServerAction<T>`, a typed stub in the islands crate, and `#[action(client = STUB)]` on the server, which fails to compile when the stub's name or form type differ from the action's. Usage is in README's "Calling actions from islands"; `examples/hello` shows it at `/rooms/{id}/book`.
  - `call(&form)` posts the same urlencoded form `<ActionForm>` does, to the same URL, through the same CSRF check, limits and `Form<T>`. With `x-cf-call: 1` the action runner answers JSON: `422` with the first error per field and about the form, or `200` with where a form would have been redirected and the flash messages, taken out of the session.
  - The token comes from `GET /_cf/csrf` (`no-store`, `Cross-Origin-Resource-Policy: same-origin`, `403` for `Sec-Fetch-Site: cross-site` or `same-site`), fetched once per page and again once after a `403`.
  - The booking island sits inside an `<ActionForm>`, so with JavaScript off the page is a plain form, with old input and errors passed in as props.
  - Tested: the server side in `examples/hello/tests/island_actions.rs` (one write per valid call, none for invalid, malformed, oversized or token-less calls), the compile-time checks with trybuild, and in Chromium (`tests/browser/booking.mjs`, in CI): a click before hydration sends one call, errors show in place with the input kept and the URL unchanged, and with JavaScript off the form posts and redirects.
- [x] `<ActionForm>` upgraded to `fetch` when an island on the page loads, without a stub (PLAN 5.5).
  - `<ActionForm>` writes `data-cf-form` on its form, the only change to its HTML. The islands script listens for `submit` on the document, so forms swapped in later need no setup. A page with no island does not load the script and posts natively, as before.
  - A submit an island already handled (`defaultPrevented`, like the booking island's call) is left alone. Otherwise the form is sent with `fetch`: same URL and method, `new FormData(form, submitter)` as multipart when the form's `enctype` says so and urlencoded otherwise, same-origin credentials, redirects followed. No extra header and no server change: the answer is the page the plain post would have produced.
  - The answer replaces `<body>` and the title (nothing else in `<head>`), then the island scan runs again on the new body; the wasm is not fetched again. After a redirect the address becomes the final URL (`pushState`) and the page scrolls to the top. After `Invalid` the address stays, the scroll stays, and the first `[aria-invalid="true"]` gets focus.
  - Back and forward across pages the script swapped in reload the page for that address (`popstate` then `location.reload()`).
  - A network error, an answer that is not HTML, or `403` or `413` submit the form natively (with the pressed button's name and value) instead; a second submit while one is in flight is ignored.
  - Tested: the form's HTML in `form.rs`, and in Chromium (`tests/browser/enhanced-form.mjs`, in CI) on `/rooms/{id}`, which now has a counter island next to its plain form: errors and old input show with no page load (a `window` marker survives) and the address unchanged, a valid post lands on the redirect target with its notice, the islands in the new body run, back reloads the earlier page, and with JavaScript off the form posts natively.
  - `<ActionForm enhance={false}>` opts one form out: it renders without `data-cf-form`, so the browser posts it and loads the next page (21/12/2026; `form.rs`, `boot.mjs`).
- [x] `coldforge dev` watches `islands/`: a save there rebuilds the wasm through the build script and reloads the page.
- [x] `coldforge new --islands`: a project with an `islands/` crate and the `build-islands` feature set up.
  - The islands crate holds a `Counter` island, which the home page renders. Its README explains the crate and the wasm target, and its Dockerfile adds `wasm32-unknown-unknown` to the build stage. The command prints the `rustup target add` line.
  - Tests: the generated project compiles (islands skipped, so the test job needs no wasm target), and the plain template stays free of islands. CI's islands job builds a generated project for real and checks in Chromium that the counter hydrates the server's HTML and reacts.
  - It combines with `--db sqlite`: the notes page then shows the counter too.
- [x] Smaller wasm: hello's bundle went from 58.8 KB to 45.5 KB gzipped (39.6 KB wasm, 5.9 KB script), and to 38.8 KB (32.9 KB wasm) with `wasm-opt`. Measured with `twiggy` on a copy of the wasm that keeps its names.
  - `serde_json` was a quarter of the wasm: its reader, error messages, `Value` (built only to turn a form into fields) and float printer. The browser now reads props and action replies with `json.rs`, a small serde `Deserializer` whose errors are fixed strings and whose floats go through `parseFloat`; `form.rs` writes an action's input straight to fields. `serde_json` is a dependency on the server only. The reader is tested against `serde_json` on valid and invalid input, decoding both into `serde_json::Value`.
  - Smaller cuts: reply maps are lists rather than `BTreeMap`s, strings are sliced with `get` (indexing brings a panic message that formats with `char`'s `Debug`), and the error reporting in each island's `mount` is shared rather than copied.
  - In release builds, `wasm-opt -Oz` runs when it is installed (`COLDFORGE_WASM_OPT` names it, `off` skips it). It is optional because it saves only 3%, so nothing needs installing; when it fails, the build warns and keeps wasm-bindgen's output.
  - Binaryen older than 116 is skipped with a warning: 108, which Ubuntu ships, shrank the wasm and broke its function table, so no island loaded in a generated app's release build. 116 and 123 were checked in a browser.
- [x] A smaller allocator, measured (18/12/2026): `lol_alloc`'s `LockedAllocator<FreeListAllocator>` (safe to construct; the single-threaded one needs `unsafe`, which islands forbid) takes hello's wasm from 49.6 to 47.3 KB gzipped, 2.4 KB of a 58.5 KB download. Not the default: see "Decided against". An app can opt in with three lines in its islands crate (`#[global_allocator]` under `cfg(target_arch = "wasm32")`).
- [ ] Smaller wasm, next: `core` is still 9.5 KB raw, mostly formatting for panic messages, which only a nightly `build-std` with immediate abort removes.
- [x] The islands script ships without its comment lines and indentation, which were a third of `boot.js` gzipped: hello's script went from 10.0 to 8.0 KB. Without it, the 0.0.8 fixes (#102) and this branch's islands together left one byte of the 60 KB budget.
- [ ] Budget headroom: hello's download is 58.0 KB of 60 (57.2 KB with `wasm-opt` 123), up from the 45.5 KB measured above as islands were added (54.7 KB at v0.0.7; `WeekPicked` and `on_js_event` add 2.5 KB; the 0.0.8 fixes add 2.9 KB). The next island in hello needs room made first.
- [x] JavaScript from islands: `#[wasm_bindgen(inline_js = ...)]` and `#[wasm_bindgen(module = "/js/x.js")]` (a crate-relative file) work.
  - Each snippet or module is embedded as a file of its own at `/_cf/islands/snippets/<hash>.js`, with the same immutable cache headers as the other island files, and the glue's import specifiers are rewritten to those URLs. The browser loads them as the ES modules they are, so no bundler or Node is involved. The hash follows the content, so an edit changes the script's URL as well; identical modules share one file.
  - Editing a `module = "..."` file rebuilds: wasm-bindgen includes it with `include_str!`, so it is in the wasm's dep-info, which the build script already reports to cargo.
  - Limit: a module cannot import another relative file (`./x.js`, `../x.js`), including `import()`. The build fails with an error naming the module and the import. Absolute URLs and bare names are left alone.
  - Tests: unit tests for the rewrite (both quote styles, the import object's key, shared files, hashes, refused relative imports) and a build of a real island crate using both kinds of JavaScript, checking the embedded files and that cargo is told about the `.js` file. Hello's islands use no snippet, so its bundle is unchanged.

### M4: Dev loop

Being built ahead of M3, because nobody outside this repository can start a project until it exists.

- [x] `coldforge new`, `dev`, `build`, `start` (step 1).
  - `new <path>` writes a project that compiles as generated (a test runs `cargo check` on it). It depends on the GitHub repository, or on a local checkout with `--coldforge-path`, and is its own Cargo workspace.
  - `build` runs `cargo build --release` and prints the binary's path; `start` builds, then runs it.
  - `dev` builds, runs the app, watches `app/`, `src/`, `public/`, `Cargo.toml` and `build.rs`, and rebuilds and restarts on save. A failed build keeps the old version running.
  - The app runs from a copy of its binary, so the next build can replace the original (Windows locks running programs).
- [x] Live reload (step 1). Server-sent events rather than a WebSocket: one direction is all reload needs, and it needs no extra dependency.
  - `dev` serves the events itself, so the browser stays connected while the app restarts. It sets `COLDFORGE_DEV_RELOAD`, and only then do pages get the reload script. Release builds never carry it.
  - A failed build shows the compiler's errors over the page; the next good build reloads.
  - Only the app's own origin may listen: compile errors can quote source code.
- [x] Markup edits inside `view!` hot reload without recompiling (step 2).
  - The markup compiler moved from `coldforge-macros` into `coldforge-markup`, a plain library, so `coldforge dev` runs the same code as the macro. Each `view!` compiles to pieces of static HTML around parts of Rust code, in blocks: the `view!`, then the children of each component tag.
  - In debug builds a `view!` asks, by `file!():line!():column!()`, whether it was handed new pieces (one relaxed atomic load until it has been). Release builds never ask.
  - On save, `coldforge dev` compares each changed `.rs` file in `app/` and `src/` with the copy the running app was built from. When only HTML differs (the code of every part, the number of `view!`s and the rest of the file the same), it writes the new pieces to a file the app reads on its next request (`COLDFORGE_DEV_TEMPLATES`), drops the app's page cache, and reloads the tab. Anything else, `islands/` included (its wasm must match the HTML), rebuilds. Edits are keyed by the built file, so added lines move nothing; a rebuild compiles them in and empties the file; files saved during a build rebuild again.
  - Tests: `coldforge-markup` (places, blocks, which edits count), `crates/coldforge/tests/hot_reload.rs` (this file edited as a string, then the compiled views write the new HTML: the macro and the parser agree on every place), the registry, the app's reader, and the CLI's state.
- [x] Targets, measured on Linux (`examples/hello`, `/about`): a markup edit visible 160 ms after the save (150 ms of it the save debounce, 1 ms to compare), a logic edit in 1.6 s. Not measured on Windows here, where linking made a logic edit 5 to 8 s.

### M5: Streaming and errors

- [x] `error.rs` and `not_found.rs`, each taking effect from its folder down (step 1). Usage is in README's "Error and not-found pages".
  - Both are pages: a `#[page]` function with any extractors, and an optional `metadata()`. The `PageError` extractor gives the status and the message; a 5xx never shows its cause.
  - A failing page or layout shows the nearest boundary inside the layouts above it, which already rendered, keeping the failure's status and headers. A `404` goes to `not_found.rs`, anything else to `error.rs`. A layout falls back strictly above its own folder; when several segments fail, the outermost decides.
  - Layouts and the page now all run to completion (`join!` rather than `try_join!`), so a failure no longer cancels its siblings: the boundary needs the layouts' views.
  - A `GET` or `HEAD` to a URL no route takes shows the `not_found.rs` of the deepest folder matching its start, with status `404`. The request goes through a router mounting that file on its folder's URL, so layouts' `Path` extractors work as on a page there.
  - Redirects and form errors pass through. No boundary, or a boundary that fails too, sends the original response.
- [x] `<Await>` and out-of-order streaming (step 2, first half). `<Await future={...}>fallback</Await>` renders the future's output where the tag is; the page does not wait for it.
  - Layouts, the page and `metadata()` still finish before the first byte, so status, headers, redirects, error boundaries and `<Head />` work as before. Only `<Await>` blocks are deferred; a block handles its own errors (it can no longer change the status), and a panicking block renders nothing.
  - The first chunk is the page up to `</body>`, each block as `<template id="cf-aN"></template>fallback<!--/cf-aN-->`, and a swap function. Blocks follow as they resolve, in any order, as `<template id="cf-rN">` plus `__cf_swap(N)`, both scripts carrying the CSP nonce. A block inside a block streams too. `</body></html>` comes last.
  - A streamed page is `private, no-store` (a block may hold a form and its CSRF token; the CSRF cookie is set on a first visit), uncompressed so gzip does not hold blocks back, and sent with `X-Accel-Buffering: no` for nginx.
  - In production the request deadline covers the body too: blocks still running then keep their fallbacks. A streaming body holds its concurrency slot until it ends.
  - A block whose future is already done when the page is sent (its data was cached, say) is written in place, with no placeholder and no fallback.
  - Without a CSP nonce the server waits for every block and sends the page whole. The fetch form swap in the islands script puts blocks in place itself; the islands script, deferred, runs after the last block, and loads at the end when only a block has an island.
  - `examples/hello`: `/rooms/{id}` streams its availability (400 ms). Tests: `crates/coldforge-view/src/deferred.rs`, `crates/coldforge-server/src/stream.rs`, `examples/hello/tests/streaming.rs`, and `tests/browser/streaming.mjs` in a real browser.
- [x] `loading.rs` (step 2, second half): a folder's loading view in the slot while its page is still rendering.
  - The page and the layouts below the `loading.rs` folder render alongside the layouts above it, every `metadata()` and the loading view. A page done by then is sent whole, as any page; otherwise the layouts go out with the loading view where the page goes, and the page follows as an `<Await>` block in the same response.
  - The head is complete in the first chunk: every `metadata()`, the page's too, is waited for.
  - A failure before the first byte (a layout above, any `metadata()`, or the page itself when it fails fast) keeps its status and error page. After it, the nearest `error.rs` or `not_found.rs` is shown in place with `<meta name="robots" content="noindex">`, a page without one gets a short message without the cause, and a redirect is followed in the browser (a meta refresh and a nonce'd `location.replace`).
  - The page cache waits for the page, so a cached or static page under a `loading.rs` is kept whole.
  - `coldforge routes` lists `loading.rs` files with the URLs they cover.
  - `examples/hello`: `/report` (500 ms) shows "Adding up the month..." first. Tests: `tests/pipeline/tests/loading.rs` (first chunk, ready pages, early and late failures, redirects, layouts below the folder, static pages), `examples/hello/tests/streaming.rs`, `crates/coldforge-cli/tests/routes.rs`.
- [x] In-order streaming, for readers without JavaScript: `streaming = "in-order"` under `[server]` (or `COLDFORGE_STREAMING=in-order`). Every block starts at once; the page is written in document order, each block in place once it resolves (blocks inside it resolve with it), with no placeholder or script. The page takes as long as its slowest block. Blocks still running at the production deadline keep their fallbacks. Out of order stays the default.
- [x] Left over from step 1: `PageError::url()` gives `not_found.rs` the URL that was requested (path and query), not its folder's, and `error.rs` the page that failed. `examples/hello` shows it.
- [x] `coldforge routes` lists the `not_found.rs` and `error.rs` boundaries, each with the URLs it covers (`not_found  /rooms/*  app/rooms/not_found.rs`).

### M6: npm bridge

The milestone's "done when", a Recharts chart rendering in an example, holds: `examples/hello` draws one at `/rooms/{id}`. Usage is in README's "npm components, where Rust has none".

- [x] Decided (18/12/2026): esbuild, with Preact as the default target. esbuild is one native binary that npm installs, stable, and fast enough to run in every build script (about 10 ms for hello's components). Preact is about 5 KB gzipped against React's 45, and `preact/compat` runs React libraries unchanged; `framework = "react"` under `[js]` in `coldforge.toml` uses React itself. Rolldown is in "Decided against".
- [x] `<JsIsland src="..." props={...} load="..." class="...">fallback</JsIsland>` (`coldforge-server`): the server renders the children inside `<cf-js-island style="display:block" data-cf-js="src" data-props="json">`, and the browser mounts the component in their place. Readers without JavaScript see the fallback.
  - `src`: `"package"` (the default export), `"package:Export"` (scoped and subpath packages too), `"./file.jsx"` or `"./file.jsx:Export"`, from the folder of `Cargo.toml`. `coldforge-bridge::spec` parses it; `view!` refuses a `src` or `load` that is not a string literal, a `src` that names nothing bundlable (an absolute path, a URL, an export that is not an identifier) and an unknown `load`, pointing at the value (trybuild `js_island_src.rs`).
  - `props`: any `Serialize`, as JSON in the attribute (escaped like any attribute). An object's fields become props, `null` none, anything else the `value` prop. Props that fail to serialize leave the fallback, with a warning in the log. The component also gets `emit(name, detail)`: a bubbling, composed `CustomEvent` from the island.
  - `load`: `"now"`, `"visible"` (200 px ahead), `"idle"` or `"interaction"`, as for `#[island]`, without the click replay.
- [x] Build (`coldforge-bridge`, feature `build`, called by `coldforge::build()`): the `.rs` files under `app/` and `src/` are read as tokens, so comments and strings never count, and every `<JsIsland ... src="...">` is collected with its file and line. None, and nothing else happens: apps without npm components need no Node, esbuild or `package.json`.
  - The loader (`loader.js`) gets a table from each `src` to a dynamic `import()` of its module, and the framework's mount code. esbuild bundles it from stdin, from the app's folder, with `--splitting`: each component is a chunk, the framework is a chunk the first component brings, and every file is named by its hash. Release builds are minified with `NODE_ENV=production`.
  - Output goes to a scratch folder and is copied to `OUT_DIR/coldforge_js` only when it changed, so an unchanged bundle does not recompile the app; files of an earlier bundle are removed. Every file is embedded and served under `/_cf/js/` with the immutable cache headers of the islands files.
  - Inputs from esbuild's metafile outside `node_modules`, plus `package.json` and the lockfile, are reported to cargo, so an edit to a component or an `npm install` rebuilds. With a `package.json`, `src/` is watched too, and `coldforge dev` watches `js/`, `package.json` and the lockfiles.
  - esbuild comes from `COLDFORGE_ESBUILD`, `[js] esbuild` in `coldforge.toml`, the nearest `node_modules` (its native binary, also on Windows), then `PATH`. Coldforge never downloads it. A missing esbuild or package fails the build saying to run `npm ci`; `COLDFORGE_SKIP_JS=1` builds without the bundle.
- [x] Pages: only a page that renders a `<JsIsland>` loads the loader (a module script in `<Head />`, or at the end of the page without one; also from a streamed `<Await>` block and on a page shown again after a failed post). The view records it apart from wasm islands, so a page with only npm components does not load the wasm islands script, and the reverse.
  - When the islands script swaps in a new body (an `<ActionForm>` posted with `fetch`), it imports the new page's module scripts and sends `cf:swap`; the loader unmounts components that left and mounts the new ones.
- [x] `examples/hello`: a Recharts bar chart of a room's occupancy on `/rooms/{id}`, over a table, from `js/Occupancy.jsx`, with Preact. The loader is about 1 KB gzipped, Preact 5 KB, and Recharts with its dependencies 132 KB, fetched only on that page when the chart nears the viewport.
- [x] `coldforge new --js`: `package.json` (Preact and esbuild, exact versions), `js/Hello.jsx` mounted on the home page, `node_modules` ignored, and a Dockerfile stage that runs `npm ci` and hands `node_modules` to the build stage, so the final image has no Node. Combines with `--islands` and `--db sqlite`.
- [x] Tests: `src` parsing, the scan (lines, comments, strings, hidden folders), the entry, `[js]` config, esbuild lookup order, and real esbuild bundles against hello's `node_modules` (chunks, hashes, untouched files when unchanged, failures naming the package); the component's HTML and escaping; the loader only where needed (head, no head, streamed, failed post); hello's page, loader and every chunk served; `coldforge new --js` bundling for real; and in Chromium (`tests/browser/chart.mjs`, `new-js.mjs`, in CI): no chunk before the chart is near, the chart replaces the table with eight bars and no CSP error, a bar's event reaches the document, the table without JavaScript, and the chart mounting again after a body swap.
- [x] Typed events from JS to Rust islands: `on_js_event("week", |w: PickedWeek| ...)` in `coldforge-island` listens on the document for a component's `emit`, reads the detail into any `Deserialize` type (a detail that does not fit is logged and skipped), and stops listening when the island goes. `examples/hello` shows the picked week in a `WeekPicked` island under the chart (`chart.mjs` clicks a bar).
- [x] Size report and budget: the build script writes each component's cost (its chunk and every chunk it imports, raw and gzipped) to `OUT_DIR`, and `coldforge build` prints it, with the loader and the framework apart. `budget_kb` under `[js]` fails the build naming each component over it. Tested with real esbuild bundles and the CLI's parsing of cargo's messages.
- [ ] Server rendering of npm components (out of scope for v0.1: they mount on the client; it would need Node or a JS engine in production, against "Node only to build").

### M7: Caching and static

- [x] `#[page(cache(revalidate = "60s", tags = ["rooms"]))]` and `cached(...)` for data (`coldforge::cache`, in the prelude).
  - One in-memory store per process for pages and data, at most 10,000 entries and 64 MiB of pages, since every query string is its own page (expired entries go first when full, then the oldest). No new dependency.
  - `cached(key, tags, ttl, || async { ... })` keeps a value for its TTL; concurrent misses on one key wait for a single load. `try_cached` keeps only `Ok` values. A key kept with another type counts as a miss.
  - A cached page renders once, then is served from memory with `x-coldforge-cache: hit`. After `revalidate` the stale copy is still served (`stale`) while one render runs in the background, as a visitor without cookies. Keys are the path and query; `HEAD` is answered from the `GET`'s copy; requests with `Authorization` bypass the cache.
  - Never kept: anything but a `200`, a response that sets a cookie or is `private`/`no-store`/`no-cache`, bodies over 2 MiB, and a page that showed a visitor's own session.
  - A page with `<Await>` blocks is rendered whole for the cache, blocks in place: the visitor on a miss waits for them, every later one gets the copy at once.
  - Concurrent misses on a page wait for one render. Visitors with a session render on their own, so personal pages never queue behind each other.
  - A page that read the session for a visitor without one (a layout looking for a flash message, say) is kept for visitors without a session only, and sent with `Vary: Cookie`; visitors with one get a live render.
  - Forms survive caching: the copy keeps a mark where the hidden fields go, and each visitor gets their own CSRF token and page field, the cookie on a first visit, and `private, no-store`. The CSP nonce is swapped per response too, so no copy repeats a nonce.
  - `examples/hello`: `/rooms` is cached with the `rooms` tag; the room page's availability is `cached` data, so after the first visit it is written in place instead of streamed. Tests: `crates/coldforge-server/src/cache.rs` (data, pages, nonces, forms, sessions, stale renders), `crates/coldforge-macros/src/segment.rs` (settings), `examples/hello/tests/cache.rs`.
- [x] `revalidate_tag` from actions drops every page and value with the tag; a load already running when it is called is not kept. hello's booking action revalidates `rooms`.
- [x] Revalidate across instances, with Redis (feature `redis`, `redis` crate `=1.8.5`, off by default; `COLDFORGE_REDIS_URL` connects it in `serve`).
  - Each instance keeps its in-memory cache in front of Redis. Pages one instance renders are kept in Redis (7 days at most, since every query string is its own page) and served by all; `shared_cached` and `try_shared_cached` keep `Serialize` values there (`cached` values stay per instance, since they need not serialize).
  - `revalidate_tag` bumps the tag's version in Redis and publishes it; every instance drops its copies. Every copy in Redis is stored with the versions of its tags when its render began, and one with an older version is never served, so a lost message or a render racing a revalidation cannot bring back a stale page. Until its own bump lands, an instance does not read copies with that tag from Redis. After the channel reconnects, an instance drops its whole in-memory cache.
  - `RedisStore` is a `SessionStore` in Redis, so a revoked session ends on every instance.
  - Tested against a real `redis-server` (`crates/coldforge-server/tests/redis.rs`, in CI on Linux), with a plain client playing another instance.
- [x] Prerendered pages with `#[page(static)]`, or `#[page(static(tags = ["docs"]))]`.
  - Kept in the page cache until a tag drops it, never stale. Every visitor gets the copy, with their own nonce and form fields, as for `cache(...)`.
  - Pages without parameters are rendered by `serve()` once the port is bound, before the first request; a page that fails is logged and renders on its first visit. Pages with parameters are rendered on each URL's first visit, then kept.
  - The same limits as `cache(...)`: a page that is not a `200`, is private, or shows a visitor's session is not kept; when the cache is full, static pages may go too and render again on their next visit.
  - `examples/hello`: `/about`. Tests: `crates/coldforge-server/src/cache.rs`, `crates/coldforge-macros/src/segment.rs`, `tests/pipeline/tests/loading.rs`, `examples/hello/tests/cache.rs`.
- [x] Prerender at build time, and `params` for pages with parameters.
  - `#[page(static(params = guides))]` names an async function returning any list of URLs (`Vec<Route>`); `serve` renders them at start with the static pages without parameters. `examples/hello`: `/docs/guide/getting-started` and `/docs/guide/deploying`.
  - `coldforge build --prerender <dir>` runs the binary once with `COLDFORGE_PRERENDER`: every static page is written as `index.html` in its folder, with every embedded file (styles, `public/`, islands, npm chunks) at its URL, and the binary exits. A page with a form is left out, since its token and action need the server; a page that does not render fails the export. `coldforge::cache::export_static` does the same from a test.
  - Tests: `crates/coldforge-server/src/cache.rs` (params, export, file names), `crates/coldforge-macros/src/segment.rs`, `examples/hello/tests/prerender.rs`, the CLI's arguments.

### M8: Ship v0.1

- [x] One binary with every asset embedded, and a generated distroless Dockerfile.
- [x] Docs site built with Coldforge itself, in `examples/site` (`cargo run -p site`): home, sixteen docs pages and this roadmap, with no JavaScript. Every page is `#[page(static)]`, so `coldforge build --prerender dist` writes the whole site as a folder for a static host (`examples/site/tests/export.rs`). New pages: Streaming and loading, Islands, Caching and static pages, Security and HTTPS (the README's islands and encryption links pointed nowhere before). Hosting it at coldforge.app is the owner's step.
- [x] Published crates and `cargo install coldforge-cli`: every crate with code is on crates.io since 0.0.9.
  - From 0.0.4, every published crate links the website as its homepage and its docs.rs page (the CLI: its guide page) as documentation on crates.io. `tests/pipeline/tests/manifests.rs` checks each one.
- [x] A public API that 0.1.x can keep (21/12/2026). The promise is in README's "Stability" and the `coldforge` crate's docs.
  - Only the `coldforge` crate is public API. Internal crates are pinned with `=`: from 0.1 on a plain version would let an app resolve `coldforge` 0.1.0 with `coldforge-macros` 0.1.1, whose code calls private items 0.1.0 does not have. `tests/pipeline/tests/manifests.rs` checks the pins.
  - `coldforge::cache` lists what apps call; the page cache's layer, settings and prerender hooks are no longer in it. `View`'s and `HtmlWriter`'s plumbing (slots, form fields, streaming) is hidden from the docs.
  - `ActionFormProps`, `JsIslandProps`, `AwaitProps` and `HeadProps` are `#[non_exhaustive]`, so a new optional prop breaks nobody. `view!` builds them as before.
- [x] Pull requests from `release...` branches test Windows and macOS too: 0.0.9 was published with a test that failed on Windows (it compared paths with `/`; the export itself was right), seen only after the merge.
- [ ] Final name check: GitHub org, domains, trademark. Looked up 21/12/2026: `coldforge` on GitHub is an organisation from 2016; `coldforge.app` is ours; two software companies use the name (coldforge.ai, vendor outage risk; getcoldforge.com, sales outreach). Trademark registers (USPTO, EUIPO, WIPO, classes 9 and 42) not searched yet.

## After 0.1

0.1 has pages, forms and islands. What an app still writes by hand is accounts, email, background work and validation, and what it still waits for is links and rebuilds. M9 to M14 cover those, in this order: the quick, visible one first, and accounts after the email they need. All of them only add, so they ship in 0.1.x; 0.2 is kept for breaking changes, once there are enough worth making.

Every milestone keeps the rules of the first nine: pages work without JavaScript, a page with no island ships none, heavy dependencies sit behind a feature, and nothing here is on unless the app asks.

### M9: Faster links

Done when: in a browser that supports it, a link the visitor is about to click opens from a page already fetched, with no script of ours; every other browser follows links as today.

- [x] Prefetch through the browser's speculation rules, served as a file named by the `Speculation-Rules` header, so the content security policy needs no inline script. Browsers without support ignore it. Checked in Chromium by `examples/hello/tests/browser/links.mjs`: the click is served from the prefetch.
- [x] A prefetch changes nothing: a request with `Sec-Purpose: prefetch` takes no flash message, does not renew the session and starts no rate limit. `route.rs` handlers and files are left out.
- [x] No stale page after a change: an action's answer clears what the browser prefetched, so a page fetched before signing out or booking is never shown after it.
- [x] A way to leave a link or a page out (`data-no-prefetch`, `[links] exclude`), and a setting for how eager it is (`[links] prefetch`).
- [x] Page transitions across real page loads, with CSS only (`@view-transition`), off by default (`[links] transitions`).
- [x] Measured on the docs site (`examples/site` behind a proxy that adds 80 ms, Chromium, the pointer on the link for 350 ms, median of 12): click to first paint 156 ms, against 240 ms with prefetch off. The whole wait for the network is gone; what is left is the browser drawing the page.

### M10: Forms, part two

Done when: hello's booking form states its rules once, on the struct, and the browser's checks and the server's errors both come from them.

- [x] Validation declared on the form's struct with `#[derive(Validate)]` (required, length, range, pattern, email, a custom function), answering `Invalid` with a message per field. The hand-written `validate()` keeps working. Patterns run on `regex-lite`: no dependencies, and linear time whatever the input.
- [x] The same rules as HTML attributes, from `form.input("name")` (`required`, `maxlength`, `min`...), so the browser checks first and the two never disagree. The server always checks.
- [x] Messages an app can reword or translate (`FormMessages`).
- [x] Uploads streamed to disk instead of held in memory, and an upload limit per action, `#[action(upload = "50MB")]` (both left over from "Ready for a first app").

### M11: Data, email and jobs

Done when: an action saves a row and queues an email in one transaction; the email is sent after a restart that happened in between, and once.

- [x] `coldforge new --db postgres`, next to `sqlite`: the same shape, with migrations at startup.
- [x] Background jobs kept in the app's own database (features `sqlite` and `postgres`, `coldforge::jobs`): typed, retried with a growing delay, and seen by one worker at a time. No separate server to run.
- [x] Scheduled jobs (every hour, every night), run once across instances.
- [x] Email over SMTP behind a feature (`mail`), written with `view!` and sent as HTML and text. In `coldforge dev` nothing is sent: messages show at a local page, `/_cf/mail`.

### M12: Accounts

Done when: `coldforge new --auth` gives an app where a visitor signs up, signs in, resets a password and signs out, with JavaScript off, and a page under a guarded folder never renders for a visitor who is not signed in.

- [x] An extractor for the signed-in user, for pages, layouts, actions and handlers. It is the app's own `User`, written by `--auth`.
- [x] A guard for a whole folder, `guard.rs`, checked before its layouts and pages run, and for its actions and `route.rs` handlers too.
- [x] Password hashing (Argon2) behind a feature (`accounts`). Sign-in is rate limited per account as well as per client, and takes the same time whether or not the account exists.
- [x] `coldforge new --auth`: the pages, actions, migrations and emails as code in the app, to change freely. Uses `session.renew()`, the session store and M11's email.
- [x] Sign out everywhere, by revoking an account's sessions.
- [x] Attack tests: session fixation, account discovery, reset links used twice or late, and ten more. They run against an app `coldforge new --auth` just wrote (`crates/coldforge-cli/tests/auth.rs`), on SQLite and on Postgres, so what is attacked is what people get.
- [x] Sign-up asks for the email address alone, and the link sent there is where the password is chosen. So nobody can set a password on an address that is not theirs, and the page's answer is the same whether or not the account exists.
- [x] A security review of the accounts code before release. No way was found to take over another person's account. Fixed from it: the queue for password hashing now answers `503` when full, attempts are counted per client too, a full table of attempts drops the right entries, and production needs an `https` `COLDFORGE_URL` for the links in emails. Left as it is: attempts are counted per instance, which the docs say.
- [ ] Next, once passwords work: passkeys, and signing in with another provider (OAuth).

### M13: Live pages

Done when: two browsers show the same list, a form sent in one updates the other within a second, on two instances with Redis as well, and no WebAssembly is involved.

- [x] A block that names a tag (`<Live tags=["rooms"]>`): when `revalidate_tag("rooms")` runs, every open page showing it gets the block's new HTML. Actions already call `revalidate_tag`, so they need no change.
  - The stream (server-sent events) says only that a tag changed; the browser then asks for its own page again and takes the block from it. So the guard, the middleware and the session run on every update, and a visitor who signed out meanwhile gets nothing. The refreshes are spread out, so a change does not bring every open page back at once.
- [x] Rendered per visitor, through the same guard as the page, so one visitor's data never reaches another.
- [x] A small script of its own, only on pages with such a block. Without JavaScript the page is as it was when it loaded.
- [x] Limits: 64 open streams per client and 2,000 in all, and streams that close on shutdown.
- [x] A typed event stream for `route.rs` handlers and islands, on the same machinery: `Topic<T>` and `Events<T>`, and `on_server_event` in an island.
- [x] Checked with two browsers on two instances (`examples/hello/tests/browser/live.mjs`, in CI with a real Redis): under 160 ms from the form sent in one to the list changed in the other.

### M14: Dev loop, part two

Done when: a code edit in hello shows in under a second (1.6 s today), and `coldforge` installs without compiling.

- [x] Prebuilt `coldforge` binaries on each GitHub release for Linux, Windows and macOS, with checksums, so installing takes seconds (`release-binaries.yml`; `cargo binstall` finds them too).
- [x] Where a rebuild goes, measured on Windows (hello, `/about`, Ryzen 5 2600X, NVMe, 28/12/2026): 4.1 to 4.7 s with Cargo's defaults. With line tables only, 3.0 to 3.2 s: 0.9 s linking, 1.2 s for the app's library, 0.3 s for the rest of its binary, 50 ms for the build script, the rest Cargo itself.
- [ ] The same on Linux and macOS.
- [x] Profile settings in new projects: line tables for the app and no debug information for dependencies. Together 2.75 to 2.9 s, and backtraces still name the app's files and lines. `rust-lld` made no difference on Windows, so new projects keep the system's linker.
- [x] `coldforge dev` waits 50 ms for more saves instead of 150, so every edit, markup included, shows 100 ms sooner.
- [ ] Under a second. What is left is mostly the app's library: less generated code per page, or splitting it.
- [ ] Hot patching of Rust code with Dioxus's `subsecond`, as an experiment. To find out: whether it can be used without Dioxus's own command, since that builds the patches, and how it deals with a struct whose layout changed.
- [ ] The first build of a new project (minutes on a cold machine): fewer and smaller dependencies.

### Carried over

- [ ] Islands: a smaller download, so the next island in hello has room (M3).
- [ ] TLS: `SecP384r1MLKEM1024` once rustls offers it.

### When someone needs it

Not planned, and not refused: each waits for an app that needs it.

- Image resizing and modern formats.
- Routes per language.
- An OpenAPI description of `route.rs` handlers.
- WebSockets beyond what Axum gives already.

Still out: React Server Components, edge runtimes, a hosting platform, and an app that lives in the browser with its own router.

## Decided against

- **The new HTML inside the live stream (M13).** Rendering a block for a visitor from the server's side would mean replaying their request without its middleware, or keeping their session's rights in memory after they changed. The page's own URL already answers both.
- **Choosing the password at sign-up (M12).** Someone could register another person's address with a password they know and wait for the owner to confirm it.
- **A jobs server, or Redis for jobs (M11).** A job saved in another system can be lost, or run, when the transaction that needed it rolls back.
- **Prerendering whole pages with speculation rules (M9).** It would run scripts and islands of pages nobody opened; fetching the HTML is most of the wait.
- **moka for the cache store (PLAN 5.8).** It brings a large dependency tree for what a mutex-guarded map with tags, TTLs and a single-flight lock per key does in a few hundred lines; revisit if contention shows up in profiles.
- **A smaller allocator by default (M3).** `lol_alloc` saves 2.4 KB gzipped, but its author calls it a learning project and every allocation and free walks the whole free list, so islands that allocate a lot (long lists, frequent updates) get slower as the page lives; dlmalloc stays, and apps can opt in.
- **Hot reloading markup by patching the DOM.** Reloading the tab is as fast here and keeps one code path; island state is lost either way, since islands rebuild.
- **Keeping `cached` values in Redis too (M7).** They need only `Clone`, and requiring `Serialize` would break every existing call; `shared_cached` is the explicit opt-in for values worth computing once for all instances.
- **Redis key sets per tag, deleted on revalidation.** A render racing the delete could write a stale copy back; versions stored with each copy rule that out without scanning keys.
- **Pages with forms in the prerendered folder.** A static host cannot issue each visitor's CSRF token or run the action, so they stay on the server instead of shipping broken forms.

- **Leptos's `reactive_graph` for signals.** Built for multi-threaded server rendering, which islands do not need, at a cost in wasm size, and its API follows Leptos's releases. Our own core is a few hundred lines (M3).
- **A separate CLI build step for islands (as cargo-leptos and Trunk do).** The app's build script builds them, so `cargo build` and `cargo test` alone produce a working binary.
- **Rolldown for the npm bridge (M6).** Rust, and it could be linked in one day, but it is younger than esbuild and not a single binary npm installs everywhere. esbuild does what the bridge needs (splitting, aliases, JSX, a metafile) today.
- **Downloading esbuild or Node from the build.** Supply chain and offline builds, as for Tailwind: the app's own `npm ci` installs esbuild, pinned in its lockfile.
- **React as the default for npm components.** About 45 KB gzipped against Preact's 5, and `preact/compat` runs the React libraries an app reaches for (Recharts in `examples/hello`). React stays one setting away.

- **ML-DSA, SLH-DSA or ML-KEM for sessions and CSRF tokens.** Both use symmetric 256-bit keys (XChaCha20-Poly1305, HMAC-SHA256), which quantum computers do not break, and the server only checks its own tokens, so no public key is involved. An ML-DSA signature (about 2.4 KB) would also crowd the 4 KB session cookie. Revisit only if a feature needs others to verify Coldforge's signatures, such as signed outgoing webhooks.
- **HQC.** NIST's 2025 backup key-exchange pick, not offered by rustls or browsers in TLS. ML-KEM covers key exchange; revisit if browsers adopt it.
- **Pure ML-KEM (without X25519) in TLS.** Browsers offer only the hybrids, and the hybrid stays safe if either half holds. The IETF is standardising pure ML-KEM over sustained objection, and the 2026 lattice papers are a reminder that ML-KEM is young; the CIRG advises hybrids. A test keeps it refused.
- **HTTPS on by default.** Most deployments end TLS at a proxy or load balancer, and the feature adds a C build (aws-lc), so it is opt-in.
- **Blocking scanners by User-Agent.** In the production logs, scanners sent ordinary Chrome and Safari strings; a list would block nobody who matters.
- **A path blocklist or WAF in the framework.** Unknown paths already answer `404` before any app code runs, and Coldforge has no files to leak at runtime. Banning addresses belongs to the proxy (CrowdSec, fail2ban), which sees every app on the host.
- **`includeSubDomains` in the default HSTS header.** It would force HTTPS on every other host under the domain, which is not the app's call. Set your own header to add it.
- **`'strict-dynamic'` in the default policy.** It turns off `'self'`, so the islands loader and every `<script src>` would need the nonce.
