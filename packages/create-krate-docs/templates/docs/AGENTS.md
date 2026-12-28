# AGENTS.md

Guidance for AI agents and human contributors working in this Krate docs site.

__PROJECT_DISPLAY_NAME__ is a [Krate](https://github.com/kratejs/krate)
documentation site. Content is Markdown/MDX under `src/content/docs/`; each file
becomes a page and each directory becomes a sidebar section. It ships with a
sidebar, table of contents, breadcrumbs, prev/next navigation, light/dark theme,
and WASM-powered full-text search (docfind). It's built with the Krate `docs`
plugin.

## Commands

```bash
npm install      # install CLI, runtime, components, and @krate/base-docs-theme
npm run dev      # dev server with hot reload (native file watching, no polling)
npm run build    # production build into dist/
npm run serve    # build and serve the production output
```

## Project layout

```
krate.config.ts          # Krate config: entry, outDir (dist), pagesDir, plugins (docs, sitemap)
tsconfig.json            # targets ES2022, jsx preserve, @/* -> src/* alias
public/                  # static assets (site.css, search script, favicon, robots)
src/
  content/docs/          # the documentation pages (Markdown/MDX)
  pages/                 # index.tsx (home), _layout.tsx shell, 404.tsx
  components/            # project components (docs shell comes from @krate/base-docs-theme)
```

- `src/content/docs/` files are auto-discovered; `order`/`title` frontmatter control
  sidebar position and page title.
- `@/` maps to `src/` (see `tsconfig.json` paths); use `@/components/...` for imports.
- `_layout.tsx` is a recognized layout convention and remains watched.
  Other `_`-prefixed files/directories are generally private; check the
  routing guide before using them as routes.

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
  `theme`/`layout`, `links`, `search`) and styling in `site.css`.

## Configuring the site

`krate.config.ts` is where the real site setup lives:

- `seo.baseUrl` / `seo.siteName` — production URL and site name.
- `plugins` — `sitemap(...)` and `docs(...)`: `contentDir`, `theme`
  (`baseDocsTheme()` from `@krate/base-docs-theme`, or your own layout/theme),
  `search` (docfind, `maxResults`), `links`
  (social links, e.g. `lucide:github`).
- `devServer.port` — default 3000.

## Key runtime APIs

- Site pages use the shared `SiteLayout` (`src/pages/_layout.tsx`); docs pages use
  the `@krate/base-docs-theme` layout via the docs plugin (`theme`).
- `Head`, `Icon`, `Link` are provided globally for head/icon/link content.
- Prefer `@krate/runtime` signals and plain `class=` in native components.
  The compiler also transpiles supported React source APIs; consult the
  React compatibility guide for limits.

## Gotchas

- `dist/` is build output; never edit it. The watcher excludes generated
  output, dependency directories, and internal artifacts while watching
  recognized layout files. Follow `.gitignore` for generated declarations.
- Don't run `krate build`/`dev` from inside `dist/`.
- If you add/rename a docs page, the sidebar and search index rebuild
  automatically on `dev`/`build`.

- Builds do not replace full TypeScript checking or browser testing. This
  template has no typecheck/test scripts or TypeScript dev dependency. If
  adding typechecking, install TypeScript locally, add a `tsc --noEmit`
  script, and generate route/content declarations with
  `npm exec -- krate types` first. Align `baseUrl` and `paths` for TypeScript:
  with `baseUrl: "./src"`, use `"@/*": ["./*"]`; Krate's project-root fallback
  can mask an alias mismatch.

## Docs

- Krate docs: https://krate.js.org/docs/
- Customizing the docs site: https://krate.js.org/docs/guides/customizing-docs/
- React compatibility: https://krate.js.org/docs/guides/react-compatibility/
