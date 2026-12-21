# Coldforge: working notes for Claude

A Rust web framework: file-based routing in `app/`, server-rendered views, actions with CSRF, one binary. The design is in [PLAN.md](PLAN.md); progress, decisions and rejected ideas are in [ROADMAP.md](ROADMAP.md), the single source of truth for direction. Code rules are in [CONTRIBUTING.md](CONTRIBUTING.md).

## Standing rules

- Discuss before building; build after an explicit go-ahead.
- Work on a branch and open a pull request: `main` is protected and merged by squash. The pull request title becomes the commit on `main`.
- Every change comes with tests. A bug fix includes a test that fails without it.
- Log shipped work in ROADMAP.md under its section, open items as `- [ ]`, and rejected ideas in "Decided against" with a one-line reason.
- Dependencies: prefer crates already in the tree, pin new ones with `=`, and give the reason in the pull request.
- Heavy optional dependencies (like aws-lc for `tls`) go behind a feature, never in dev-dependencies, which cannot be optional.

## Run, test, check

```sh
cargo run -p hello                     # http://127.0.0.1:3000
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p coldforge-server -p coldforge --all-targets --features tls -- -D warnings
cargo test --workspace --all-targets
cargo test -p coldforge-server --lib --features tls
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo +1.100 check --workspace --all-targets   # MSRV
cargo clippy -p coldforge-router --all-targets --features islands -- -D warnings
cargo clippy -p coldforge-island -p hello-islands --target wasm32-unknown-unknown -- -D warnings
cargo test -p hello --release --test islands  # islands budget (release only)
```

`examples/hello` renders an npm component (`<JsIsland>`, a Recharts chart), which its build script bundles with esbuild from its `node_modules`: run `npm ci` in `examples/hello` once, and again when its `package.json` changes. The bridge's tests and `coldforge new --js`'s test bundle with that install too. `COLDFORGE_SKIP_JS=1` builds without it (CI's clippy, docs and MSRV jobs do).

HTTPS locally, with the test certificate (trusted by nothing):

```sh
cargo build -p hello --features coldforge/tls
cd examples/hello && PORT=3443 \
  COLDFORGE_TLS_CERT=../../crates/coldforge-server/tests/fixtures/tls-test-cert.pem \
  COLDFORGE_TLS_KEY=../../crates/coldforge-server/tests/fixtures/tls-test-key.pem \
  ../../target/debug/hello
openssl s_client -connect 127.0.0.1:3443 -groups X25519MLKEM768 </dev/null | grep Negotiated
```

`cargo test` prints an "unused workspace dependency `serde_path_to_error`" warning; it predates the HTTPS work and is harmless.

## Deploy

Nothing is deployed yet. Apps run `serve()`: plain HTTP behind a proxy, or HTTPS directly with the `tls` feature (see README, "HTTPS and post-quantum key exchange"). Settings come from `coldforge.toml` with environment overrides; production (`COLDFORGE_ENV=production`, the generated Dockerfile's default) refuses to start without `COLDFORGE_SECRET` (32+ random characters). `GET /_cf/health` is the liveness probe.

## Current state

- Version 0.1.0. M0 to M8 are done for v0.1. Releases within 0.1 must not break apps: only the `coldforge` crate is public API (README, "Stability"), internal crates are pinned with `=`, and code only generated code calls is `#[doc(hidden)]`.
- Latest (the "make them all" pull request): view! markup hot reload (M4): the generator lives in the new `coldforge-markup` crate; `coldforge dev` sends markup-only edits to the running app through the JSON file named by `COLDFORGE_DEV_TEMPLATES` (160 ms instead of a 1.6 s rebuild). M7: `#[page(static(params = fn))]`, `coldforge build --prerender <dir>` (or `COLDFORGE_PRERENDER`) exports static pages, and the `redis` feature shares the page cache, `revalidate_tag` and sessions between instances (`COLDFORGE_REDIS_URL`; its test needs `redis-server` and `COLDFORGE_REQUIRE_REDIS=1`). M6: typed events from JS to Rust islands (`on_js_event`) and a size report in `coldforge build`. Also: configurable rate limits, hashed `public/` files and `asset!`, `Session::renew()` and session stores, TLS certificate reload, in-order streaming, and docs site pages for islands, streaming and HTTPS (every site page is `#[page(static)]`).
- Then the issue sweep #107 to #119, mostly the npm bridge: imported CSS, retries, nested and failing components, exports that replace the last one, Redis pages per build, and `params` with `State` and `Result`.
- Before that: the issue sweep #84 to #99 (#102): enhanced forms, islands disposed on page swaps, `each_item`, streaming and cache fixes; npm components (`<JsIsland src="./js/Occupancy.jsx" props={...}>`, bundled by `coldforge-bridge` with esbuild under `/_cf/js/`), `loading.rs`, `#[page(static)]`, and islands calling server actions.
- Browser checks: run hello, then the `.mjs` files in `examples/hello/tests/browser` with `http://127.0.0.1:3000`, after `npm ci` there; `new-islands.mjs` and `new-js.mjs` run against an app made by `coldforge new --islands --js`; `node boot.mjs` (the islands script) and `node js-loader.mjs` (the npm loader, with Preact and React) need no server. `examples/hello/islands` is a crate of its own; hello's build script compiles it to wasm (needs `rustup target add wasm32-unknown-unknown`; `COLDFORGE_SKIP_ISLANDS=1` skips it).
- The islands bundle is 58.0 KB of the 60 KB budget (57.2 KB with `wasm-opt`, which release builds run when they find version 116 or later): the next island in hello needs room made first.

## Next

See ROADMAP.md, "After 0.1": M9 (faster links) first, then M10 to M14 in order. Also open: the islands budget headroom, smaller wasm, `SecP384r1MLKEM1024` once rustls has it, and the trademark search for the name.
