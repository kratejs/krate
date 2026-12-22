# AGENTS.md

Guidance for AI agents and human contributors working in this Krate app.

__PROJECT_DISPLAY_NAME__ is a [Krate](https://github.com/kratejs/krate) app - a
Go-native, static-first web framework with signal-based reactivity. Pages are
TSX/JSX that compile to static HTML at build time by default, and a route can
opt into SSR, streaming, API routes or server actions. Interactivity is hydrated
by a tiny signal-based runtime (`@krate/runtime`) rather than shipping React.

## Commands

```bash
npm install      # install deps (@krate/core CLI + @krate/runtime + @krate/components)
npm run dev      # dev server with hot reload (native file watching, no polling)
npm run build    # production build into dist/
npm run serve    # build and serve the production output
npm run check    # build, then the accessibility, SEO and size checks
npm run typecheck # krate typecheck (krate types, then tsc --noEmit)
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
  styles/            # global.css, imported by _layout.tsx
```

- `src/pages/_layout.tsx` wraps every page in a shared shell (nav + footer).
- `src/pages/404.tsx` is the not-found page.
- `@/` maps to `src/` (see `tsconfig.json` paths); use `@/components/...` for imports.
- Treat any file/dir whose name starts with `_` as internal/private (e.g.
  `_layout.tsx`); the watcher and compiler skip these, so don't add routes there.

## Page & component conventions

- Default-export a component from each file in `src/pages/`; the filename becomes
  the route.
- Use the `Head` component for per-page `<head>` content (title, meta).
- **Native signals are the convention here.** Use `createSignal(initial)` ->
  `[read, write]` (call `read()` to read), `createEffect`, and `createMemo` from
  `@krate/runtime`, with `class=`, as in `src/components/Counter.tsx`. This
  needs no `@types/react`.
- **React imports also compile.** Krate lowers supported React source
  (`import { useState, useReducer, useEffect, useMemo, useCallback, useRef, useContext, Suspense } from "react"`,
  `className`, `onClick`, functional updaters, etc.) to signals and plain
  `class=` HTML at build time with no `react` package, no config flag, and no
  React runtime shipped. Both `className=` and `class=` work.
- **Typechecking React imports:** `krate build`/`krate dev` compiles `"react"`
  imports with no extra dependency, and `className` type-checks out of the box.
  If you run `npm run typecheck` (`krate typecheck`) on files that import from
  `"react"`, install `@types/react` as a devDependency and add
  `import "@krate/runtime/react-types";` in an ambient `.d.ts` (for example
  `src/krate-react.d.ts`). To start from React idioms instead, scaffold with
  `create-krate-app --template react`.
- **Known limits & diagnostics:** Unsupported or divergent React patterns emit
  coded `KR` diagnostics (`KR2xxx` for effects/hooks, `KR3xxx` for class
  components/error boundaries, `KR5xxx` for events/forms, `KR6xxx` for list
  keys, `KR7110`/`KR7115` for client APIs in server/static tiers, `KR8xxx` for
  islands/compat). Run `krate explain <CODE>` (or MCP `explain_diagnostic`) for
  the rule. Compiled npm React packages run as Preact islands rather than source
  lowering. See https://krate.js.org/docs/guides/compatibility/ for the full
  support matrix.
- CSS modules: import `styles from './X.module.css'` for component-scoped styles;
  global styles live in `src/styles/global.css`, imported by
  `src/pages/_layout.tsx`, so they go through Krate's CSS pipeline (Tailwind,
  minification, content-hashed file names). `public/` is for files served
  as-is.

## Key runtime APIs

- `createSignal(initial)` -> `[read, write]`; call the read fn to get the value
  (or import React hooks from `"react"`, which compile to signals at build time).
- `Head`, `Script`, `Link`, `Image` are provided globally for head/link/assets.

## MCP server

`krate mcp` gives an agent the compiler's view of this app over the Model Context
Protocol. New apps include `.mcp.json` for Claude Code, which starts the local
krate through `npx --no krate mcp --allow-tasks typecheck` (run `npm install`
first), so the `typecheck` tool is available from the first session. Run
`npx krate mcp install` to also configure Cursor (`.cursor/mcp.json`) and VS Code
(`.vscode/mcp.json`); it takes `--client claude|cursor|vscode`, `--dry-run`,
`--force` and `--allow-tasks typecheck` (the same opt-in the scaffolded `.mcp.json`
has). Useful tools, in the order you usually need them:

- `dev_server_status` / `dev_server` / `get_errors` / `get_logs` - run `krate dev`
  and read its build, browser and server errors with KR codes (`explain_diagnostic`
  explains a code).
- `explain_page` / `why_hydrated` / `why_in_bundle` / `list_islands` - why a page
  ships JavaScript and what it weighs.
- `get_project_metadata` / `get_config` / `list_api_routes` / `list_middleware` /
  `env_check` - project facts (env check never returns values).
- `audit_page` / `typecheck` / `bundle_report` / `upgrade` - quality gates, types,
  size and upgrade steps.
- `edit_file` / `apply_patch` / `undo` - edits are a dry-run diff until `apply: true`
  and reversible.

Other tools that run project code (`dev_server`, `page_check`) need
`allowTasks` entries in `.krate/mcp.json` or `--allow-tasks` in the client config. Full list: the MCP Server page of the
Krate docs.

## Gotchas

- `dist/` is build output - never edit, and the dev watcher ignores it plus
  `.krate`, `node_modules`, `.git`, and `_`-prefixed internal files.
- Don't run `krate build`/`dev` from inside `dist/`.
- The compiler runs as a Go binary; runtime/type errors surface as compile
  errors on `dev`/`build`. If TypeScript typechecking is needed beyond what the
  CLI reports, `npm run typecheck` (`krate typecheck`, which is `krate types` then `tsc --noEmit`) uses the project
  tsconfig; `src/krate-env.d.ts` is generated, not committed.

## Docs

- Krate docs: https://krate.js.org/docs/
- Getting started: https://krate.js.org/docs/getting-started/
- React compatibility: https://krate.js.org/docs/guides/react-compatibility/
- Compatibility matrix: https://krate.js.org/docs/guides/compatibility/

## Krate docs

- With the Krate MCP server, use `search_docs`.
- Without it, read the docs on disk if `node_modules/@krate/docs` exists. Start at `node_modules/@krate/docs/INDEX.md`.
- If it does not exist, run `npm i -D @krate/docs@<version of @krate/core>` (optional, not a dependency of this project), or use https://krate.js.org/llms.txt.
