---
title: Troubleshooting
order: 10
description: Common Krate errors and how to fix them.
---

# Troubleshooting

## Build fails with `expected X, got EOF`

A construct is unterminated. Common causes:

- An unclosed JSX element (`<div>` with no `</div>`).
- An unclosed expression or string.
- A missing `)` or `}`.

The diagnostic points at `file:line:col`; check the line it names and just
before it.

## `spawn .../bin/krate EACCES`

The compiler binary is not executable. Krate restores the bit on an installed
binary when it can, so this means it could not: `node_modules` belongs to another
user, or the volume is mounted `noexec`. Reinstall as the user who runs `krate`,
or run `chmod +x` on the path in the error. `0.5.0-beta.2` shipped without the bit
and has no automatic repair; see [Upgrading](/docs/guides/upgrading/).

## `config uses imports/requires but could not be executed`

The compiler could not evaluate `krate.config.ts` in-process (esbuild plus the
embedded JS runtime). This usually means a dependency is missing. Run
`npm install` in the project root, then retry.

## `@krate/runtime` / `@krate/components` not found

The Node sidecar and bundler resolve packages from `node_modules`. Install the
dependencies:

```sh
npm install
```

If you use SSR, ensure `@krate/runtime` is installed (it ships the sidecar
renderer).

## CSS classes have no effect

- **Tailwind:** classes are collected from the files listed in `tailwind.content`
  (defaults to `src`). A class built dynamically (e.g. `"text-" + color`) cannot
  be detected - use a full literal class name, or add the file to `content`.
- **CSS Modules:** import the module and reference `styles.foo`; a bare class
  name in a `.module.css` import is scoped.

## Dev server 404s / no hot reload

- The watcher ignores `dist`, `.krate` (which holds the dev server's own output, `.krate/dev-out`), `node_modules`, and `_`-prefixed files.
- In a git work tree it also ignores git-ignored files and directories that no
  page, layout or API route imports, such as a `data/` directory an API route
  or a background job writes into. Writing them does not rebuild the site.
  A git-ignored file that a build imports (generated source) still rebuilds it.
- If you renamed a page, wait for the rebuild banner; a compile error blocks the
  reload (the browser shows a build-error overlay).
- The dev dock shows the state: `Rebuilding ...` while the watcher builds, the
  rebuild time when it is done, and `Reconnecting to dev server` when the page
  lost the dev server. Its Activity tab lists every rebuild and what it changed,
  and its Logs tab shows the dev server's output without switching to the
  terminal. `Alt+K` and **Restart dev server** or **Clear .krate cache and
  rebuild** fix most stuck states.
- Check the terminal for `Watching ... for changes`.

## `krate check` fails on an intentional pattern

Disable the specific rule rather than the whole category:

```ts
checks: {
  rules: {
    "a11y/color-contrast": "off",
    "perf/js-budget": "warning",
  },
  failOn: "error",
}
```

See [Quality Checks](/docs/features/quality-checks/) for the rule list.

## SSR pages return stale ISR content

- ISR serves cached HTML and refreshes in the background. Increase/reduce
  `revalidate` on the page to change cadence.
- Missing or slow refreshes: check the terminal for `ISR revalidation failed`.
- The cache persists to `dist/.krate/isr-cache.json`; delete it to force a cold
  start.
- A 500 on the first visit of an ISR page after a deploy is a failed first
  render: Krate does not serve the HTML baked at build. See
  [when an ISR page is first rendered](/docs/guides/caching-and-revalidation/#when-an-isr-page-is-first-rendered).

## Port already in use

Set a different port:

```ts
devServer: { port: 3210 }
```

In `krate dev` the SSR renderer and the other sidecars listen on free loopback ports the OS
picks, so dev servers on neighbouring ports do not collide (`ssr.rendererPort` pins the renderer).
`krate serve` and `krate start` derive them from the server port (`port + 10` for the renderer).

## Generated JS is larger than expected

- Run `krate check` - `perf/js-budget` reports per-route JS.
- Move logic into a **server component** (`// @server` or `*.server.tsx`) so it
  ships no client JS.
- Confirm you are not importing a large module into a client component.

## Type errors on generated routes/content

Run `krate types` to regenerate `.krate/types/*.d.ts`, then `npx tsc --noEmit`.
Editors cache declarations - reload the TS server if types look stale.

## Imports

- **`cannot resolve import`** - the build stops at the import statement when a
  relative path, a `tsconfig` path alias or an npm package cannot be found.
  Check the spelling and extension (`./util.js` finds `util.ts`), the
  `baseUrl` and `paths` in `tsconfig.json`, or run `pnpm add <package>`.
- **JSON, `?raw` and `?url`** - `import data from "./data.json"` (default,
  named or namespace imports), `import text from "./note.txt?raw"` (the file as
  a string) and `import logo from "./logo.svg?url"` (the hashed asset URL) are
  inlined as constants, so they render in static HTML and are available to
  client code. Invalid JSON is reported with its file, line and column.
- **Images, fonts and other assets** - `import logo from "./logo.svg"` is the
  file's hashed URL (`/assets/logo-<hash>.svg`) in pages, client components
  and React islands alike; render it with `<img src={logo} alt="" />`. An SVG
  is not a component as with SVGR in Next.js: `<Logo />` on an SVG import is
  reported at build time. Paste the markup into a component instead.
- **npm packages in client code** - functions imported from an npm package
  (`import { format } from "date-fns"`) and called from handlers, effects or
  expressions are bundled for the browser into the page script, tree-shaken and
  resolved with the `browser` (and `development` or `production`) export
  conditions. Node built-ins (`node:fs`) cannot run in the browser and are
  reported where they are imported.
- **`package.json` `imports`** (`#util`) resolve like Node. Workspace packages
  that ship Krate TSX source are compiled as source.
- **Source maps** - with `--sourcemap` the hydration script maps event
  handlers and expression bindings back to their position in the `.tsx` file.
