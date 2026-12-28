# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> React oracle

The real React 19 and zod 4 that tests compare Krate with. Private, never published.

[![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Version matrix](https://krate.js.org/docs/guides/version-matrix/)

## What uses it

The tests live in `packages/compiler/internal/build/`:

- `react_differential_test.go` compiles React-source fixtures with Krate and
  renders the same fixtures with `render.mjs`, then compares the HTML. Known
  differences are listed in a divergences file; `KRATE_REACTDIFF_UPDATE=1`
  rewrites that list.
- `react_browser_diff_test.go` bundles production React from this package and
  compares browser behavior against Krate's output (set `KRATE_BROWSER`).
- `realreact_test.go` and `islandzod_test.go` bundle this package's React and
  zod into island tests.

## `render.mjs`

```sh
node render.mjs <dir-with-.mjs-fixtures>
```

Imports each `.mjs` fixture in the directory, renders its default export with
`renderToStaticMarkup`, and prints a JSON object mapping fixture name to
`{ html }` or `{ error }`.

## Running

Run `pnpm install` at the repo root so `node_modules` exists here, then run
the Go tests from `packages/compiler`. When the dependencies are missing the
tests skip; `KRATE_REQUIRE_E2E=1` turns that skip into a failure (CI sets it).
