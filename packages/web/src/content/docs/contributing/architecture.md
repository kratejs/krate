---
title: Architecture
order: 2
description: How the Krate compiler works - lexing, parsing, bundling, rendering, CSS, markdown, search, and typed routes.
---

# Architecture

How Krate works internally. This is aimed at contributors; for using Krate, see
the [Core Concepts](/docs/core-concepts/) and [Features](/docs/features/).

## The compiler pipeline

Start at `crates/krate-cli/src/main.rs` for command dispatch. For a build,
follow the project through these crates.

1. `krate-config` loads settings. `krate-jseval` runs JavaScript in Opon.
2. `krate-frontend` uses Oxc to parse TSX, resolve imports and discover modules.
3. `krate-bundler` compiles pages. `krate-ir` defines the intermediate
   representation and `krate-renderer` emits markup and hydration code.
4. `krate-build` stages output, caches compilation results and publishes the
   site. See [rendering internals](/docs/contributing/rendering/) for request-time work.

## Markdown & MDX

`krate-markdown` handles Markdown and MDX. For the docs plugin, start at
`crates/krate-build/src/docs.rs` for page metadata, navigation and search.

## CSS pipeline

`krate-css` processes stylesheets. Follow imports from `krate-bundler` when
debugging which styles reach a page.

## Tailwind generation

The compiler generates utilities in Rust. See [Styling](/docs/core-concepts/styling/)
for the supported syntax.

## Docs search

`krate-build` writes the JSON index. Its `pagefind` feature, enabled in the
CLI by default, indexes HTML in process when the site selects Pagefind.

## Typed routes & content

Run `krate types` to regenerate the app's declarations. Check the discovered
routes and collections in `krate-build` if a declaration is missing.

## MCP server

`krate mcp` exposes tools from `crates/krate-tools/src/mcp`.
