---
title: Customizing the Docs Site
description: Theme and extend the docs plugin.
order: 2
---

# Customizing the Docs Site

The `docs` plugin turns a `src/content/docs/` directory into a full documentation
site. This guide walks through the moving parts.

## Enable the plugin

```ts
import { defineConfig, docs } from '@krate/core';
import { baseDocsTheme } from '@krate/base-docs-theme';

export default defineConfig({
  plugins: [
    docs({
      contentDir: "src/content/docs",
      title: "My Docs",
      theme: baseDocsTheme(),
      search: { enabled: true, engine: "pagefind" }, // recommended; "docfind" | "json"
      links: [{ icon: "lucide:github", url: "https://github.com/me/project" }],
    }),
  ],
});
```

| Option | Description |
|--------|-------------|
| `contentDir` | Markdown/MDX docs directory (default `src/content/docs`) |
| `title` | Title shown in the docs navbar |
| `layout` | Path to your layout component |
| `theme` | Alias for `layout` (path, installed npm package, or factory - see [Theming](#theming)) |
| `sidebar` | Custom sidebar override |
| `links` | Social links rendered in the navbar |
| `search` | Search bar options (see [Search](/docs/features/search/)) |
| `rootLayout` | Wrap generated docs pages in the app's root `_layout` (default `false`, see [Using the app's root layout](#using-the-apps-root-layout)) |
| `defaultTheme` | Colour mode when none is stored: `"light"`, `"dark"` or `"system"` (default, follows `prefers-color-scheme`) |
| `themeScript` | Inject the pre-paint colour-mode script (default `true`, see [Colour mode](#colour-mode)) |
| `pageMarkdown` | Write each page's Markdown as `<page>/index.md` (default `true`, see [Markdown pages](#markdown-pages)) |

## What the plugin generates

For every markdown page, the plugin generates a TSX page into `.krate/gen/docs/`
that renders your layout component with a single typed props object
(`DocsLayoutProps` from `@krate/plugin`) carrying:

- The **sidebar tree** (from the directory structure + frontmatter `order`)
- The **table of contents** (from headings)
- **Breadcrumbs**
- **Prev/Next** navigation links
- **Search** hints (`search: { placeholder, hotkey }`) for the theme's own
  `DocsSearch` component

The plugin does not inject any chrome itself: the theme (layout component) owns
the entire page shell - its JSX is the only markup around the rendered content.
The generated page passes render props only, so a theme can lay out the sidebar,
breadcrumbs, search, and footer however it likes.

It also writes `docs/data/sidebar.json` and `docs/data/search-index.json` plus
the search assets (Pagefind bundle, or docfind WASM) under `docs/search/`.

## File conventions

```
src/content/docs/
  index.md               -> /docs/
  getting-started.md     -> /docs/getting-started/
  guides/
    index.md             -> /docs/guides/
    advanced.md          -> /docs/guides/advanced/
```

Sidebar sections come from directories; page order within a directory comes
from the frontmatter `order` field. Each directory's `index.md` becomes the
section landing page and names the section:

- The section title is the index page's `sidebar.label`, else its `title`, else
  the folder name ("cli" becomes "Cli").
- The section position is the index page's `sidebar.order` (or `order`). It sorts
  among the sibling pages by that number, and on a tie the page comes before the
  section. A section whose index sets no order stays after the pages, sorted by title.

Prev/next links follow the sidebar a reader sees, including a `sidebar` array or
`{ from: "file" }` override, walked depth-first with a section's index page first.
A page the sidebar does not list (for example `sidebar: { hidden: true }`) gets no
prev/next links; with `sidebar: "none"` they follow the page order instead.

Docs URLs follow the site's `trailingSlash` setting: they end in `/` by default and
carry none with `trailingSlash: "never"`. This covers the sidebar, prev/next,
breadcrumbs, the language and version switchers, `sidebar.json` and the search index.

A page whose file name is a route convention name (`template`, `loading`, `error`,
`404`, `not-found`, `500`, `403`, `401`, `forbidden`, `unauthorized`, or anything
starting with `_`) still renders as an ordinary docs page at its own URL.

## Using the app's root layout

Generated docs pages live under `.krate/gen/docs/`, outside `pagesDir`, so by
default none of your app's layouts wrap them: the docs theme owns the whole shell.
That means the fonts, global CSS, and `<html>`/`<body>` attributes you set in
`src/pages/_layout.tsx` do not reach the docs. Opt in with `rootLayout`:

```ts
docs({ contentDir: "src/content/docs", theme: baseDocsTheme(), rootLayout: true })
```

Every generated page (including the tag and category pages) is then wrapped in
`pagesDir/_layout.*`, the same way a page at `src/pages/docs/...` would be: the root
layout's markup is outermost, the theme's layout is inside it, and the root layout's
`<Head>` content (`<html lang>`, `<body>` attributes, metadata, stylesheets) is merged
into the docs page. Only the root layout applies: layouts in route groups or in
other directories do not.

With `rootLayout` on, a theme should render its shell as a plain element such as
`<div>` or `<main>`, and leave `<html>`, `<body>` and the document `<title>`
chrome to the root layout; set `<html>`/`<body>` attributes through `<Head>`.
`@krate/base-docs-theme` and `@krate/simple-docs-theme` already do this, so
the page has exactly one `<html>` and one `<body>`. The default (`false`) leaves
existing sites unchanged.

## Colour mode

The docs plugin adds a small script to every page's `<head>` that sets
`data-theme` on `<html>` before first paint, from the choice stored in
`localStorage` (key `theme`, or the theme's `themeStorageKey`) or, when nothing is
stored, from `defaultTheme`:

| `defaultTheme` | Nothing stored |
|----------------|----------------|
| `"system"` (default) | follow `prefers-color-scheme` |
| `"light"` | light |
| `"dark"` | dark |

A visitor's stored choice always wins. Set `themeScript: false` to drop the script
entirely, for a theme or root layout that manages the colour mode itself. The
plugin passes the same settings to the theme as `props.colorMode`
(`{ default, prePaint, storageKey }`), and `@krate/base-docs-theme`'s toggle
starts from them. If the root layout renders `ThemePrePaint` from
`@krate/base-docs-theme/shell` (which takes `defaultTheme` too), the two scripts
carry the same `data-krate-once="theme-prepaint"` marker and the page keeps one.
A custom script you want kept once per page can use the same attribute.

## The layout component

The layout is a normal Krate TSX component receiving a single `DocsLayoutProps`
object (`pageTitle`, `siteTitle`, `sidebarItems`, `tocItems`, `breadcrumbs`,
`prev`/`next`, `socialLinks`, `currentPath`, `routeBase`, tag/category links,
`colorMode`, and optional `options`). It renders `{children}` for the content and owns all
surrounding chrome.

Each `tocItems` entry is `{ title, id, depth, html? }`. `title` is the heading's
plain text. `html` is set only when the heading has inline formatting, and holds
sanitized inline HTML (text escaped; only `code`, `em`, `strong`, `kbd`, `sub`,
`sup` and `s`, without attributes; the heading anchor is removed). A theme
renders it with `dangerouslySetInnerHTML` when present and falls back to
`title`; `@krate/base-docs-theme` does.

A page's `# Heading` is part of `children`, so a layout cannot put the frontmatter
`description` below the title by itself. A theme can opt in with
`titleSlot: true` in the descriptor it returns from `defineDocsTheme`. The docs
plugin then removes the leading `<h1>` from `children` and passes it as
`titleHTML`; render it, then the description, then `{children}`. Themes without
the flag keep the heading in `children`. Both built-in themes use it.

## Markdown pages

Every docs page also exists as Markdown: `/docs/guide/` has
`/docs/guide/index.md`. It holds the title, the description and the text, without
MDX imports, and its links work outside the page.

Both built-in themes show a **Copy page** button that copies this file, for
example to paste into an AI chat. To hide the button, or to write no Markdown
files at all:

```ts
docs({ theme: baseDocsTheme({ copyPage: false }) });
docs({ pageMarkdown: false }); // the button goes too
```

Drafts and pages behind [`auth.protect`](/docs/features/authentication/) get no
file. If your own `middleware.ts` guards some docs pages, make sure it covers
their `index.md` too, or turn `pageMarkdown` off.

Your own theme gets the file's URL as `markdownUrl`; it is missing when the page
has none.

## Theming

The default `@krate/base-docs-theme` package ships the stock shell - navbar,
sidebar, table of contents, breadcrumbs, prev/next, and light/dark mode - as a
single composable component. Use its `baseDocsTheme()` factory:

```ts
import { baseDocsTheme } from '@krate/base-docs-theme';

docs({
  contentDir: "src/content/docs",
  theme: baseDocsTheme(),
});
```

The theme's tokens (layout, fonts, light colours and the `--krate-*` tokens it maps
for `@krate/components`) are declared on plain `:root`; only the dark colours use
`:root[data-theme="dark"]`. A design system that maps `--krate-*` (or the layout
tokens) at `:root` in a stylesheet loaded after the theme takes effect in both modes.

The theme preloads its own Inter and JetBrains Mono on docs pages. The build cannot
tell that your CSS replaced `--font-sans` and `--font-mono`, so a site that uses
other fonts can turn preloading off with
[`fonts: { preload: false }`](/docs/reference/config/#fonts) (this stops the
preload links for every font, your own included).

### Zero-JS theme

`@krate/simple-docs-theme` is a lighter shell whose chrome ships no client
runtime. The color-theme switch and mobile drawer compile to CSS signals; the
sidebar and mobile table of contents use native `<details>` disclosures and
links. It has no client-side search UI, so point `searchHref` at a search page
or leave it out:

```ts
import { simpleDocsTheme } from '@krate/simple-docs-theme';

docs({
  contentDir: "src/content/docs",
  theme: simpleDocsTheme({ searchHref: "/search/" }),
  search: { enabled: false },
});
```

Setting `search.enabled: false` keeps the docs plugin from emitting its search
script; `searchHref` then links to a search page you own. Style the theme with
the `--simple-*` custom properties (`--simple-accent`, `--simple-bg`,
`--simple-fg`, `--simple-border`, and so on).

You can swap the whole docs shell with the `theme` option instead of `layout`.
A theme is one of:

- **A path** (`"./src/components/my-layout.tsx"` or an absolute path) - a plain
  layout component, exactly like `layout`. Setting both `layout` and a
  `theme` that points elsewhere is an error.
- **An installed npm package** - a bare specifier like `"@krate/base-docs-theme"`
  is emitted as-is, so the theme's own CSS and sub-components flow through the
  bundler graph. Resolution walks up from the project root through
  `node_modules`.
- **A factory descriptor** via `defineDocsTheme` from `@krate/plugin`:

```ts
import { defineDocsTheme } from '@krate/plugin';

export default defineDocsTheme({
  name: "my-docs-theme",
  // layout?: string                     // override component path
  // module: string                      // default: this file (import.meta.url)
  options: { primaryColor: "teal" },     // forwarded as docsProps.options
});
```

Theme options are forwarded to the component as `docsProps.options`, so one
published theme can be configured per-site without forking it.

The theme's layout component is whatever the module **default-exports**; pages
import it and pass every docs data field in as props. It can render that data
itself or hand it to imported sub-components - nothing about the layout is
hardcoded by the docs plugin.

### Styling

Docs pages are built exactly like normal pages, so a layout's CSS is imported
the normal way and bundled into the site's global stylesheet:

```tsx
// In your docs layout component:
import "./docs-theme.css";
```

Docs pages link that global stylesheet automatically - no manual
`<link>` and no special `docs-styles.css` file. This works for relative CSS
imports in the project (`./theme.css`), from an installed theme package, or for
site-wide styles in a page/layout module.

Notes:

- Search styles come from the `.krate-docs-search-*` classes in the theme's
  `search.css` - override them from your own imported stylesheet, or replace
  `DocsSearch` with your own UI against `window.__krateSearch`.
- Interactive behavior (sidebar, TOC tracking, theme toggle) lives in the theme
  component itself (`@krate/base-docs-theme`), not a separate script.
  `@krate/simple-docs-theme` takes the opposite approach: its chrome has no
  runtime, using CSS signals and native disclosures instead.

Use CSS custom properties to retheme: `--color-primary`, `--color-bg`,
`--color-fg`, `--color-border`, `--radius`, etc.

## Writing docs content

See [Markdown & MDX](/docs/core-concepts/markdown/) for frontmatter and
content features, and [Search](/docs/features/search/) for tuning search
relevance.
