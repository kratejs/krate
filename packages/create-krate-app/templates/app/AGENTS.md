# AGENTS.md

Guidance for AI agents and human contributors working in this Krate app.

__PROJECT_DISPLAY_NAME__ is a [Krate](https://github.com/kratejs/krate) app — a
Go-native static site generator with signal-based reactivity. Pages are TSX/JSX
that compile to static HTML at build time; interactivity is hydrated by a tiny
signal-based runtime (`@krate/runtime`). This template uses native Krate
signals; supported React source syntax can also be transpiled by the compiler
(see the React compatibility guide for limits).

## Commands

```bash
npm install      # install deps (@krate/core CLI + @krate/runtime + @krate/components)
npm run dev      # dev server with hot reload (native file watching, no polling)
npm run build    # production build into dist/
npm run serve    # build and serve the production output
```

The `krate` CLI is the Go binary from `@krate/core`; `npm run dev` starts a
native fs watcher and rebuilds on change.

## Project layout

```
krate.config.ts      # Krate config: entry, outDir (dist), pagesDir (src/pages), publicDir
tsconfig.json        # targets ES2022, jsx preserve, @/* -> src/* alias
public/              # static assets served at /
src/
  pages/             # file-based routes: index.tsx -> /, 404.tsx, _layout.tsx shell
  components/        # reusable components + CSS modules
```

- `src/pages/_layout.tsx` wraps every page in a shared shell (nav + footer).
- `src/pages/404.tsx` is the not-found page.
- `@/` maps to `src/` (see `tsconfig.json` paths); use `@/components/...` for imports.
- `_layout.tsx` is a recognized layout convention and its edits trigger
  rebuilds. Other `_`-prefixed files/directories are generally private and
  do not become standalone routes; check the routing guide for exceptions.

## Page & component conventions

- Default-export a component from each file in `src/pages/`; the filename becomes
  the route.
- Use the `Head` component for per-page `<head>` content (title, meta).
- Prefer `createSignal` and related native APIs from `@krate/runtime` in
  this template. `onClick={() => setCount(c => c + 1)}` works. For imported
  React source, consult the supported transpilation APIs before rewriting it.
- Use plain `class=` (not `className`).
- CSS modules: import `styles from './X.module.css'` for component-scoped styles;
  global styles live in `public/` (e.g. `global.css`).

## Key runtime APIs

- `createSignal(initial)` -> `[read, write]`; call the read fn to get the value.
- `Head`, `Script`, `Link`, `Image` are provided globally for head/link/assets.

## Gotchas

- `dist/` is build output; never edit it. The dev watcher excludes generated
  output, dependency directories, and internal artifacts; recognized layout
  files remain watched. Follow `.gitignore` for generated route declarations.
- Don't run `krate build`/`dev` from inside `dist/`.
- `dev`/`build` report compiler diagnostics; they do not replace a full
  TypeScript check or browser testing. The template has no typecheck/test
  scripts or TypeScript dev dependency. If adding typechecking, install
  TypeScript locally, add a `tsc --noEmit` script, and generate route/content
  declarations with `npm exec -- krate types` (or a build) first. Align
  `baseUrl` and `paths` for TypeScript: with `baseUrl: "./src"`, use
  `"@/*": ["./*"]`. Krate's project-root fallback can mask an alias mismatch.

## Docs

- Krate docs: https://krate.js.org/docs/
- Getting started: https://krate.js.org/docs/getting-started/
- React compatibility: https://krate.js.org/docs/guides/react-compatibility/
