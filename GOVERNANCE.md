# Governance

## Roles

- **Maintainer**: owns the roadmap, reviews and merges pull requests, cuts releases. Today that is [@konstantinos193](https://github.com/konstantinos193).
- **Contributor**: anyone who opens an issue, a discussion or a pull request.

Regular contributors with a track record of good reviews and merged work may be invited to become maintainers.

## How decisions are made

- Day-to-day changes: decided in the pull request by the reviewing maintainer.
- Design decisions (anything listed in PLAN.md section 8, new public APIs, new file conventions, new dependencies in core crates): proposed in an issue or discussion labelled `design`, open for comment for at least 7 days, then decided by the maintainers. The outcome is written into PLAN.md or `docs/`.
- If maintainers disagree, the project lead (@konstantinos193) decides.

## Repository rules

These are enforced by GitHub rulesets on `main`, not just written down:

- Changes reach `main` only through pull requests.
- One approving review from a code owner is required. Stale approvals are dismissed on new pushes.
- All review conversations must be resolved before merge.
- CI must pass.
- History is linear (squash merge only). Force pushes and deletion are blocked.
- Release tags (`v*`) can only be created by maintainers and cannot be moved or deleted.

## Releases

Coldforge follows [Semantic Versioning](https://semver.org/). Before 1.0, a minor version bump (0.x to 0.y) may contain breaking changes, and the changelog will say so.
