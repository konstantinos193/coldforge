# Contributing to Coldforge

Thanks for wanting to help. Coldforge is early, so the most useful contributions right now are design feedback on [PLAN.md](PLAN.md), focused bug reports, and small, well-scoped pull requests against the current milestone.

## Ground rules

1. **Talk before you build.** For anything larger than a bug fix or a docs change, open an issue or a discussion first and wait for a maintainer to agree on the approach. Pull requests that add features nobody agreed on may be closed without review.
2. **One change per pull request.** Keep it small enough to review in one sitting. Refactors go in their own pull request, separate from behaviour changes.
3. **Everything goes through a pull request.** Nobody pushes directly to `main`. Force pushes and branch deletion on `main` are blocked.
4. **CI must be green.** Formatting, Clippy (with warnings as errors), tests and docs all have to pass before merge.
5. **A maintainer must approve.** Every pull request needs one approving review from a code owner. New commits after approval dismiss the approval.
6. **Be kind.** Everyone follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Code rules

- **No `unsafe`.** The workspace forbids it. If a crate truly needs it (the WASM runtime may), that is a design discussion first, and every block gets a `// SAFETY:` comment.
- **No `unwrap()` or `expect()` outside tests.** Return errors with context instead.
- **No panics on user input.** Malformed requests, files or markup must produce errors, not crashes.
- **Public items are documented.** `missing_docs` is on. Say what it does and when it fails.
- **Tests come with the change.** Bug fixes include a test that fails without the fix. New behaviour includes tests that show it.
- **Errors point at the user's code.** Macro errors must span the offending token, not the macro call.
- **Dependencies are a cost.** Adding a crate needs a reason in the pull request. Prefer crates already in the tree (Axum, Tower, Tokio, serde).
- **Secure defaults stay on.** Security headers, CSRF, the action rate limit and connection limits have no off switch; an app replaces a header by setting its own. New endpoints under `/_cf/` say nothing about the build, version or environment (scanners ask for `/actuator/env`, `/env`, `/debug/vars` and `/metrics` all day).
- **Never deserialise a client's object graph.** Data from the browser (forms, uploads, and island calls when they come) goes into a typed struct with a size limit, behind the CSRF check. React Server Components' generic payloads are what made React2Shell possible.
- **Queries take bound parameters.** No `format!` into SQL, shell commands or paths, whatever the source of the value.
- **A new attack in the logs becomes a test.** Add its paths to `tests/pipeline/tests/attack-corpus.txt`.
- **0.1.x releases do not break apps.** What the docs of the `coldforge` crate show, the file names in `app/`, `coldforge.toml` and the `COLDFORGE_*` variables keep working; a breaking change waits for 0.2. Hide what only generated code calls with `#[doc(hidden)]`, and mark structs that may grow `#[non_exhaustive]`. The JSON `coldforge dev` sends a running app keeps its format within a minor version too, since the installed command and the app's crate may be different patch releases.
- **Internal crates are pinned with `=`** in the root `Cargo.toml`, since generated code calls their private items. `tests/pipeline/tests/manifests.rs` checks it.
- **Minimum supported Rust version** is set in the root `Cargo.toml` (`rust-version`). Raising it is a breaking change and needs a note in the pull request.

## Before you push

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
```

## Commits and pull requests

- Write commit subjects in the imperative, under 72 characters: `router: reject duplicate dynamic segments`.
- Prefix with the crate or area when it helps: `router:`, `view:`, `macros:`, `cli:`, `docs:`, `ci:`.
- Fill in the pull request template. Link the issue it closes (`Closes #12`).
- Pull requests are merged with **squash merge**, so the pull request title becomes the commit on `main`. Make the title count.

## Reporting bugs

Use the bug report template. Include the Coldforge version or commit, your OS, `rustc --version`, the smallest app that shows the problem, what you expected and what happened.

## Security issues

Never in public issues. Follow [SECURITY.md](SECURITY.md).

## License of contributions

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Coldforge by you, as defined in the Apache-2.0 license, shall be dual licensed under MIT OR Apache-2.0, without any additional terms or conditions. By opening a pull request you confirm you have the right to submit the work under these terms.
