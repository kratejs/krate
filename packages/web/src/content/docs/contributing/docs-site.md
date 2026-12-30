---
title: How these docs work
description: Follow a Markdown page from the content directory through Krate's docs plugin and into your browser.
---

# How these docs work

This site is a Krate project in `packages/web`. Its docs plugin reads
`src/content/docs` at build time. Try [Your First Page](/docs/first-page/).
Its source is `first-page.md`, and its public route is `/docs/first-page/`.

## Navigation and search

`docs-sidebar.ts` sets the order of both reading paths. The base theme
selects a platform from the URL, expands the active group and keeps the
previous and next links on the same platform. The site checks those links
against `docs/data/sidebar.json` after building.

[Pagefind](/docs/features/search/) indexes the generated pages. Search with
Ctrl+K or Command+K. Use the arrow keys and Enter to open a result.
Use Alt+Shift+Left or Alt+Shift+Right to step through articles.

## What runs in the browser

View the page source and look for the article heading. Krate writes it into
HTML at build time. The drawer, search and examples add browser behaviour.
[Watch a signal update](/docs/core-concepts/reactivity/) or
[inspect the generated code](/demos/compiled/).

## Read from a tool

Use [the compact index](/llms.txt), [the full text](/llms-full.txt) or the
article menu to get Markdown. The [MCP server](/docs/features/mcp/) exposes
framework documentation to editors through `krate mcp`.

## Work locally

From a checkout with dependencies installed and workspace packages built,
run the following commands.

```sh
pnpm --filter @krate/web build
pnpm --filter @krate/web preview --no-build
```

See [Writing docs](/docs/contributing/docs/) for conventions and
[Customizing the docs site](/docs/guides/customizing-docs/) to build your own.
