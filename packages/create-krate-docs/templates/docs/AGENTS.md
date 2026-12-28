# AGENTS.md

Guidance for AI agents and human contributors working in this Krate docs site.

__PROJECT_DISPLAY_NAME__ is a [Krate](https://github.com/kratejs/krate)
documentation site. Content is Markdown/MDX under `src/content/docs/`; each file
becomes a page and each directory becomes a sidebar section. It ships with a
sidebar, table of contents, breadcrumbs, prev/next navigation, light/dark theme,
and full-text search (Pagefind in production builds). It's built with the Krate
`docs` plugin.

## Commands

```bash
npm install      # install deps (@krate/core CLI + @krate/runtime + @krate/components)
npm run dev      # dev server with hot reload (native file watching, no polling)
npm run build    # production build into dist/
npm run serve    # build and serve the production output
npm run check    # build, then the accessibility, SEO and size checks
npm run typecheck # krate typecheck (krate types, then tsc --noEmit)
```

## Project layout

```
krate.config.ts          # Krate config: entry, outDir (dist), pagesDir, plugins (docs, sitemap)
tsconfig.json            # targets ES2022, jsx preserve, @/* -> src/* alias
public/                  # static assets served as-is (search script, favicon, robots)
src/
  content/docs/          # the documentation pages (Markdown/MDX)
  pages/                 # index.tsx (home), _layout.tsx shell, 404.tsx
  styles/site.css        # site styles, imported by _layout.tsx (bundled and minified)
  components/            # project components (docs shell comes from @krate/base-docs-theme)
```

- `src/content/docs/` files are auto-discovered; `order`/`title` frontmatter control
  sidebar position and page title.
- `@/` maps to `src/` (see `tsconfig.json` paths); use `@/components/...` for imports.
- Treat any file/dir whose name starts with `_` as internal/private; the watcher
  and compiler skip these.

## Writing docs

Add Markdown/MDX files under `src/content/docs/`. Frontmatter:

```md
---
title: Getting Started
order: 1
---

# Getting Started
```

- Directories create collapsible sidebar sections.
- Headings become the table of contents; GFM tables, task lists, admonitions,
  and code highlighting are enabled (see `markdown` config in
  `krate.config.ts`).
- The docs shell (navbar, sidebar, TOC, breadcrumbs, prev/next, light/dark
  mode) comes from the `@krate/base-docs-theme` package via `theme:
  baseDocsTheme()` in `krate.config.ts`. The `docs` plugin only passes render
  props to the theme; it does not generate chrome components. Prefer
  configuring behavior in `krate.config.ts` (docs plugin options, e.g.
  `theme`/`layout`, `links`, `search`) and styling in `src/styles/site.css`.

## Configuring the site

`krate.config.ts` is where the real site setup lives:

- `site.url` / `site.name` - production URL and site name.
- `plugins` - `sitemap(...)` and `docs(...)`: `contentDir`, `theme`
  (`baseDocsTheme()` from `@krate/base-docs-theme`, or your own layout/theme),
  `search` (`enabled`, `engine`, `maxResults`; Pagefind by default), `links`
  (social links, e.g. `lucide:github`).
- `devServer.port` - default 3000.

## Key runtime APIs

- Hit pages use the shared `SiteLayout` (`src/pages/_layout.tsx`); docs pages use
  the `@krate/base-docs-theme` layout via the docs plugin (`theme`).
- `Head`, `Icon`, `Link` are provided globally for head/icon/link content.
- React source idioms (`useState`, `useEffect`, `className`, etc.) compile to
  Krate signals with no `react` dependency or runtime shipped (install
  `@types/react` plus `import "@krate/runtime/react-types";` in an ambient
  `.d.ts` if you run `tsc` on `"react"` imports). Native `@krate/runtime`
  signals (`createSignal`) and `class=` also work. See
  https://krate.js.org/docs/guides/compatibility/ for supported APIs and KR
  diagnostics.

## Gotchas

- `dist/` is build output - never edit; the dev watcher ignores it plus `.krate`,
  `node_modules`, `.git`, and `_`-prefixed internal files.
- Don't run `krate build`/`dev` from inside `dist/`.
- If you add/rename a docs page, the sidebar and search index rebuild
  automatically on `dev`/`build`.

## Docs

- Krate docs: https://krate.js.org/docs/
- Customizing the docs site: https://krate.js.org/docs/guides/customizing-docs/

## Krate docs

- With the Krate MCP server, use `search_docs`.
- Without it, read the docs on disk if `node_modules/@krate/docs` exists. Start at `node_modules/@krate/docs/INDEX.md`.
- If it does not exist, run `npm i -D @krate/docs@<version of @krate/core>` (optional, not a dependency of this project), or use https://krate.js.org/llms.txt.
