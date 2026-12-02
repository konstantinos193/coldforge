# Coldforge

**Next.js conventions, one Rust binary, no Node in production, and React still usable where you need it.**

[![CI](https://github.com/konstantinos193/coldforge/actions/workflows/ci.yml/badge.svg)](https://github.com/konstantinos193/coldforge/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

> **Status: pre-alpha.** Routing and server rendering (M1) and actions (M2) work: `app/` folders become typed routes, layouts nest, `view!` renders escaped HTML, and forms post to `#[action]` functions with CSRF protection, field errors and redirects, JavaScript optional. Islands and the dev loop are next. The design lives in [PLAN.md](PLAN.md) and work is tracked against its milestones.
>
> Try it: `cargo run -p hello`, then open <http://127.0.0.1:3000/rooms/1> and send the booking form. The app is in [examples/hello](examples/hello).

## The idea

Pages are **cold**: rendered to HTML on the server, zero JavaScript by default. Only the parts you mark as islands **heat up** in the browser. When the ecosystem has something Rust does not (charts, rich text editors, date pickers), you drop in an npm component as an island instead of rewriting it.

```rust
use coldforge::prelude::*;

#[page]
async fn page(Path(id): Path<u32>, db: State<Db>) -> Result<View> {
    let room = db.room(id).await?;
    Ok(view! {
        <h1>{room.name}</h1>
        <BookButton room_id={room.id} />
        <JsIsland src="recharts:LineChart" props={room.occupancy} />
    })
}
```

## Principles

1. **Server first.** A page ships no WASM or JS unless it contains an island.
2. **The compiler checks the app.** Routes, links, action calls and props are typed.
3. **Conventions over configuration.** The `app/` folder is the router.
4. **No waterfalls.** Every layout and page in a route loads in parallel.
5. **One binary.** `coldforge build` produces a single executable with all assets embedded.
6. **Do not fight npm.** Rust everywhere by default, npm components as an escape hatch.
7. **Stand on existing crates.** Axum, Tower, Tokio, serde. Write only what is new.

## Workspace

| Crate | Purpose |
|---|---|
| `coldforge` | Facade crate, re-exports, prelude |
| `coldforge-router` | Scans `app/`, generates typed routes |
| `coldforge-macros` | `view!`, `#[page]`, `#[layout]`, `#[action]`, `#[island]` |
| `coldforge-view` | `View` type, HTML rendering, escaping, streaming |
| `coldforge-server` | Axum integration and request pipeline |
| `coldforge-island` | WASM runtime: signals, hydration, DOM patching |
| `coldforge-bridge` | npm islands: bundling and mounting React components |
| `coldforge-cache` | Route and data cache, tags, revalidation |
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
