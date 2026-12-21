# Security policy

## Supported versions

The latest minor release (0.1.x now) receives security fixes, as patch releases on crates.io. Older minor releases do not: upgrade to the latest.

## Reporting a vulnerability

**Do not open a public issue, discussion or pull request for a security problem.**

Report it privately through GitHub: go to the [Security tab](https://github.com/konstantinos193/coldforge/security) and choose **Report a vulnerability**. Include:

- what the issue is and which crate it affects
- steps or a minimal app to reproduce it
- the impact as you understand it

## What to expect

- An acknowledgement within 7 days.
- An assessment and a plan within 14 days.
- A fix, a GitHub security advisory and a RustSec advisory (for published crates) once a patch is ready. You will be credited unless you ask not to be.

Please give us a reasonable window to ship a fix before disclosing publicly.

## Areas we care about most

Output escaping in `view!` and `View`, CSRF protection on actions, path handling for `public/` and the router, deserialisation of action and island payloads, and anything that lets a request crash or exhaust the server.
