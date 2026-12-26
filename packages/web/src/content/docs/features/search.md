---
title: Search
order: 8
description: Search your docs with the built-in JSON index or Pagefind.
tags:
  - search
  - pagefind
  - docfind
  - wasm
categories:
  - features
---

# Search

The docs plugin writes a JSON search index by default. Press Ctrl+K
(Cmd+K on macOS) to open the search dialog in the default theme.

## Configuration

For a large site, enable Pagefind in the docs plugin.

```ts
docs({
  contentDir: "src/content/docs",
  title: "Docs",
  search: { engine: "pagefind", maxResults: 8 },
})
```

Search is enabled by default and shows up to 10 results. Set
`search.enabled` to `false` to turn it off.

## Engines

### pagefind (recommended)

Krate indexes built HTML in process using [Pagefind](https://pagefind.app).
Deploy the entire `pagefind/` directory. The browser fetches chunks as needed
and falls back to JSON if it cannot load Pagefind. The Rust build uses the
indexer's default options.

### docfind

Older configs may specify `"docfind"`. The 0.7 site search client uses JSON
for that setting. The separate [MCP tool](/docs/features/mcp/) still uses
docfind to search Krate's own documentation.

### json

The browser searches `docs/data/search-index.json` locally. This is the
default when the docs plugin receives no engine setting.

## Improving results

Use descriptive titles and headings. Pagefind indexes the docs content marked
with `data-pagefind-body` so navigation text stays out of the results.

## Customizing the UI

The search assets live in `dist/docs/search/` after a build. Search is a theme
concern: `@krate/base-docs-theme` renders its `DocsSearch` component, a button
that opens a modal search dialog (keyboard navigation, highlighted matches,
recently opened results, a live result count), and styles it with the
`.krate-docs-search-*` classes. Override those classes from your own stylesheet,
or render your own search UI against the headless `window.__krateSearch` API.
`Ctrl+K` (`Cmd+K` on macOS) opens the dialog by default. Set `search.hotkey`
(for example `"/"`) to change the shortcut, or `"off"` to disable it.

`DocsSearch` also works outside the docs, for example in a marketing site's
header. Import it from `@krate/base-docs-theme/search`; on a page that does not
advertise the search module it reads the module URL from the docs index page
(`docsUrl`, default `"/docs/"`):

```tsx
import { DocsSearch } from "@krate/base-docs-theme/search";

<DocsSearch placeholder="Search docs" />
```

The search module (`docs/search/search.<hash>.js`) is minified and
content-hashed, and by default it is not loaded with the page: `DocsSearch`
fetches it the first time the button is focused, hovered or the dialog opened,
and the first query waits for it. A custom search UI can do the same: the module
URL is in `<meta name="krate-search-src">`; inject a script with it and wait for
the `krate:search-ready` event.

With [i18n](/docs/guides/internationalization/) enabled the index spans every
locale and results are limited to the language of the page being viewed.
