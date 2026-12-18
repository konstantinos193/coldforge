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

- Version 0.0.7 on crates.io. M0 to M2 done; M3 to M7 in progress; "Ready for a first app" items being worked through.
- Latest: npm components (M6): `<JsIsland src="./js/Occupancy.jsx" props={...}>` mounts a Preact (or React) component over a server-rendered fallback; `coldforge-bridge` finds every one in `app/` and `src/` and bundles them with esbuild into hashed chunks under `/_cf/js/`. `examples/hello` draws a Recharts chart at `/rooms/{id}`; browser check `chart.mjs`, and `new-js.mjs` for `coldforge new --js`. Before that, `loading.rs` (M5) and `#[page(static)]` (M7): `examples/hello` shows them at `/report` and `/about`; static pages without parameters are rendered by `serve()` at start. Before that, islands call server actions (M3): `ServerAction<T>` stubs in the islands crate, `#[action(client = ...)]` on the server, `GET /_cf/csrf` for the token. `examples/hello` shows it at `/rooms/{id}/book`. Browser checks: run hello, then `node counter.mjs`, `lazy.mjs` and `booking.mjs` in `examples/hello/tests/browser` with `http://127.0.0.1:3000`, after `npm ci` there. `examples/hello/islands` is a crate of its own; hello's build script compiles it to wasm (needs `rustup target add wasm32-unknown-unknown`; `COLDFORGE_SKIP_ISLANDS=1` skips it). The islands bundle is 45.5 KB of the 60 KB budget (38.8 KB with `wasm-opt` installed, which release builds run when they find it).

## Next

See ROADMAP.md: M6's typed events from JS to Rust islands, hashed `public/` files, M7's prerendering.
