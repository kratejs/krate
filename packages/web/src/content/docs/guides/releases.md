---
title: Release notes
description: Changes in Krate 0.7 and the migration steps for Web and Native projects.
---

# Release notes

The 0.7 series is a prerelease. Check your project with `krate version` and
[upgrade related packages together](/docs/guides/upgrading/).

## Less JavaScript

**0.7.0-beta.2 · 2 January 2027**

Each page gets [the least JavaScript that can run it](/docs/reference/config/#build):
code that updates its HTML directly, else a compact runtime, else the whole one.
Markup that never changes stays in the HTML only. Lists and interactions that
were slower in beta 1 than in 0.6 are fast again. `krate migrate` can list what
there is to port in a [Vue and Vite project](/docs/guides/migrating-from-vite/#vue-projects).

## First beta

**0.7.0-beta.1 · 30 December 2026**

[`krate verify`](/docs/cli/#krate-verify) checks responsive layouts from the
CLI and [over MCP](/docs/features/mcp/#agent-vision). `@krate/primitives` has
unstyled controls and [`@krate/search`](/docs/features/search/) searches a site.
`krate migrate` can install, verify and roll back a move from Next.js. Native
apps can try the experimental [native renderer](/docs/native/renderer/).

## scriptc

**0.7.0-alpha.8 · 26 December 2026** · Experimental

API handlers can use [scriptc](/docs/features/api-routes/). This release also
fixes a cache isolation issue in the 0.7 alphas. If a page reads cookies or
headers inside Suspense after streaming starts, Krate renders it per visitor.
Upgrade before serving those pages with `krate start` or `krate serve`.

## Opon

**0.7.0-alpha.7 · 25 December 2026**

Opon runs build scripts and embedded TypeScript host code. To run API handlers
in the server process, [choose Opon](/docs/features/api-routes/#running-routes-inside-the-server-opon).
Node remains the default for API routes, middleware and SSR.

## Development builds

**0.7.0-alpha.6 · 24 December 2026**

Faster incremental builds and fixes for visual editors that change files while
`krate dev` is running. See the [CLI guide](/docs/cli/).

## Rust host code

**0.7.0-alpha.5 · 23 December 2026** · Labs

Native apps can call [Rust functions](/docs/native/rust-host/) alongside
Go and TypeScript. Add `".krate/native/types"` to the project's TypeScript
`rootDirs` alongside `"."` to resolve generated imports.

## Breaking changes

- **Removed in 0.7** · [Go components](/docs/features/go-components/) and [Go build plugins](/docs/features/plugins/#go-plugins) were deprecated in 0.6. Go API routes remain available.
- **Labs** · [Native](/docs/native/), [3D and canvas packages](/docs/guides/labs/) have a separate stability policy.

[Full changelog](https://github.com/kratejs/krate/blob/dev/CHANGELOG.md) ·
[Releases and downloads](/changelog/) · [Version matrix](/docs/guides/version-matrix/)
