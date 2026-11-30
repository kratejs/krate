# @krate/web - the Krate documentation website

The site at [krate.js.org](https://krate.js.org), built with Krate itself. It
is private (never published) and doubles as a large build smoke test. It uses
the `docs` plugin with `@krate/base-docs-theme` (sidebar, edit links,
feedback, full-text search), a typed `blog` content collection, sitemap,
robots and feed plugins, build checks (a11y, SEO, budgets), a demos gallery
and an in-browser playground that runs the compiler as WebAssembly.

## Layout

```
src/content/docs/   Documentation content (Markdown + MDX); also embedded into the compiler
src/content/blog/   Blog posts (typed `blog` content collection)
src/pages/          Landing page, blog, demos, playground, roadmap, changelog, showcase, 404
src/demos/          One folder per demo, plus registry.ts (the gallery as data)
src/home/           Landing page sections
src/components/     Shared page components (demo shell, playground UI, counter demo)
src/playground/     Playground example projects (examples.ts)
src/data/           benchmarks.json and compat-matrix.json (see below)
src/styles/         site, home, demos and playground CSS
public/             Static assets, redirects and headers; public/playground holds the engine
scripts/            Build, check and end-to-end scripts
krate.config.ts     Framework config (docs plugin, content collections, SEO, feeds, checks)
```

## Development

Requires the Krate CLI (`@krate/core`, a dependency of this package).

```sh
pnpm install        # at the repo root: links workspace packages
pnpm dev            # dev server on http://localhost:3000
pnpm build          # production build into dist/
pnpm serve          # serve the production build (alias: pnpm preview)
pnpm typecheck
```

`pnpm build` runs, in order: `scripts/build-playground.mjs`,
`build-compiled-demo.mjs`, `build-demo-sources.mjs`, `krate build`, then
`check-output.mjs`, which asserts things that only show up in the generated
HTML (empty hrefs, missing social and manifest assets).

| Script                      | What it does |
| --------------------------- | ------------ |
| `pnpm build:playground`     | Builds the playground engine into `public/playground` (compiler wasm, runtime and component packages, examples). Needs Go on `PATH`; without it the script warns and the page shows a fallback, unless `KRATE_REQUIRE_PLAYGROUND=1`. |
| `pnpm build:demos`          | Rebuilds the compiled-output demo data and the demo source listing (`src/demos/sources.json`). |
| `pnpm test:playground`      | Smoke test for the playground engine. Run `build:playground` first. |
| `pnpm test:playground:e2e`  | Headless Chromium test of the `/playground/` page against `dist/`. |
| `pnpm test:demos:e2e`       | Headless Chromium test of the homepage and every demo against `dist/`. |
| `pnpm test:docs`            | `krate build`, which fails on broken docs content. |

The e2e scripts need a built `dist/` and Playwright's Chromium
(`pnpm exec playwright install chromium`).

## Docs vs blog

- **Docs** (`src/content/docs/`) are rendered by the `docs` plugin: sidebar,
  table of contents, prev/next, search, and `hreflang` for translations. Add a
  page by dropping a `.md`/`.mdx` file with frontmatter (`title`, `order`,
  optional `description`, `sidebar`, `keywords`). A file at
  `docs/<dir>/<page>.md` is served at `/docs/<dir>/<page>/`.
- **Blog** (`src/content/blog/`) is a typed content collection declared in
  `krate.config.ts` and read with `getCollection('blog')` from `src/pages/blog/`.
  Post slugs map to `/blog/<slug>/` via `generateStaticParams`.

## Generated content

Some docs and data are generated from other places in the repo. Run
`pnpm sync:docs` at the repo root after changing their sources, and
`pnpm check:docs` to verify.

- `src/data/benchmarks.json` is written by `node packages/benchmark/src/run.mjs publish`;
  the landing page reads it, and `scripts/sync-benchmarks.mjs` generates
  `src/content/docs/guides/benchmarks.md` and the scores in the root README
  from it. Do not edit those by hand.
- `src/data/compat-matrix.json` is the public compatibility matrix; it
  generates `src/content/docs/guides/compatibility.md`. Run
  `pnpm check:matrix` after changing it.
- The docs under `src/content/docs/` are copied into the compiler for the MCP
  docs search (`scripts/sync-krate-docs.mjs`).

## Search

Docs search defaults to **Pagefind** in production (a post-build pass over the
built HTML) and **docfind** (WASM) during `krate dev`, with a JSON index as the
fallback. See the [search docs](https://krate.js.org/docs/features/search/)
for the engine matrix.

## Docs

- [Playground](https://krate.js.org/docs/guides/playground/)
- [Customizing docs](https://krate.js.org/docs/guides/customizing-docs/)
- [Contributing to the docs](https://krate.js.org/docs/contributing/docs/)
- [Benchmarks](https://krate.js.org/docs/guides/benchmarks/)
