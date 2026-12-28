---
title: Version Matrix
description: Supported React, Preact, Node, Bun, Deno, Go, Rust, and browser versions.
order: 15
---

# Version Matrix

Krate's compatibility claims are backed by the CI jobs in
`.github/workflows/rust-ci.yml` and `ci.yml`. A version is listed here only when CI exercises it,
or the limitation is called out explicitly.

## React and Preact

| Surface | Versions | Coverage |
| --- | --- | --- |
| React source | React 18 semantics; React 19 actions and hooks | React 18 corpus plus the React 19 reference app, compared with recorded React output |
| React 19 reference | React 19 | `packages/react-oracle` (oracle side of the differential) |
| Compiled packages / islands | Preact 10.20.0, 10.24.0, 10.29.8 | Island tests in Chromium on each version, plus browser conformance |
| Preact minimum | 10.20.0 | The build warns below this; islands use hooks and compat APIs that older releases can break |

Compiled packages run on Preact, not React. Preact's compat layer follows React
18 behavior closely; React 19-only semantics inside a compiled package remain a
documented island limit (for example `useFormStatus` is idle).

## JavaScript runtimes

| Runtime | Versions | Scope |
| --- | --- | --- |
| Node.js | 20, 22, 24, 26 | API routes, server actions, SSR |
| Bun | not tested in CI | `ssr.apiRuntime: "bun"` |
| Deno | not tested in CI | `ssr.apiRuntime: "deno"` |

Each Node version is a separate job that builds a site, serves it with `krate
start`, edits it in `krate dev` and runs its deployed `server.mjs`. Bun and Deno
have no such job yet.

Node 20 reached end of life on 2026-04-30 and no longer gets security fixes.
Krate still declares `engines.node >= 20` and CI still runs it, but new
projects should use an active or maintenance LTS line (22, 24, or 26).

## Toolchain and browsers

| Component | Coverage |
| --- | --- |
| Rust | 1.98 minimum for the compiler workspace |
| Go | The version in `packages/compiler/go.mod`, for Go API routes, on Ubuntu, macOS, and Windows |
| Chromium, Firefox, WebKit | Hydration, islands and routing in each browser |
| Node package manager | pnpm 11.9.0 (CI and repo `packageManager`) |

Node runs the npm wrapper and the default JavaScript sidecar. Opon runs in process. The core
compiler itself is a single native binary; static sites do not need Node at runtime.

## Release gate

`pnpm check:release` is the v1 release-readiness gate. It verifies that this
page names every CI-tested Node, Preact, and browser version; the docs and
examples define complete performance budgets; every diagnostic code has a generated reference entry; the safe codemod
tests and guides are present; every partial compatibility row has a documented
divergence; and the three-reference-app migration verification plus rollback
APIs still exist. CI runs it with the other version, matrix, roadmap, and docs
checks, and the release workflow publishes only a commit whose full CI run
passed.