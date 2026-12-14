# AGENTS.md

For this reliability branch, read [HANDOFF.md](HANDOFF.md) for the tested
checkpoint, commands, known limits and next steps.

Guidance for AI agents and human contributors working on **Krate** itself (the
monorepo). For the AGENTS.md that ships inside scaffolded apps, see
`packages/create-krate-app/templates/app/AGENTS.md`.

Krate is a Go-native web framework. A single Go binary (`krate`) lexes, parses
and bundles TSX into static HTML plus a small signal-based hydration runtime (about 22 KB gzipped for a counter
page; production builds ship only the runtime features a site references), with
optional SSR/ISR/streaming and JS/Go API routes served via Node (`node`/`bun`/
`deno`) and Go sidecars. There is no required bundler/JS toolchain on the client:
the compiler emits plain HTML/CSS/JS.

Notable internal subsystems (`packages/compiler/internal/`):

- `lexer`, `parser`, `astprint`, `astjson` - TSX/JSX front end and AST tooling.
- `bundler`, `resolver`, `css`, `csssignals`, `irtree`, `renderer` - module
  graph, CSS pipeline, IR, and codegen.
- `build` - the build/dev/serve orchestration (`Builder`), server actions, dev watcher, SSR and
  API sidecars, `krate inspect`/`check`, deploy adapters, `gitinfo`.
- `jseval` - esbuild + embedded QuickJS (`modernc.org/quickjs`) evaluation, used
  to run `krate.config.ts` and `tailwind.config.*` in-process (no `tsx`).
- `diag`, `escape`, `config`, `check`, `mcp`, `plugin`/`pluginapi`, `deploy`.

## Prerequisites

- **Go** - the version in `packages/compiler/go.mod`.
- **Node.js 20+** and **pnpm** - for the JS packages, the compiler's sidecars
  (`generateStaticParams` runs bundled ESM on the configured runtime), and the
  benchmark harness.

## Repository layout

```
packages/
  compiler/            Go compiler + CLI (`krate`)
    cmd/krate/         CLI entry point
    internal/          lexer, parser, bundler, renderer, build, css, config,
                       jseval, check, mcp, plugin, deploy, diag, escape, ...
    ast/               AST types (public, used by pluginsdk)
    pluginsdk/         Go plugin SDK
  runtime/             @krate/runtime - signals, DOM, router, server renderer (TS)
  components/          @krate/components - component library (TSX)
  core/                @krate/core - npm CLI wrapper + platform binaries
  plugin/              @krate/plugin - plugin authoring types (TS)
  ts-plugin/           @krate/ts-plugin - TS language service plugin for editors
  base-docs-theme/     @krate/base-docs-theme - default docs theme
  web/                 the krate.js.org docs site (also a build smoke test)
  create-krate-app/    app scaffolder + templates
  create-krate-docs/   docs-site scaffolder + templates
  benchmark/           cross-framework build/API benchmark harness + fixtures
examples/              example app used by integration tests
scripts/               repo tooling (docs sync, platform packages, versioning)
```

## Commands

```sh
# From repo root:
pnpm dev               # run the compiler in dev against examples/
pnpm build             # sync docs + build every JS package
pnpm test              # sync docs + JS (Vitest) tests + go test ./...
pnpm test:js           # JS tests only (Vitest, per package)
pnpm typecheck         # tsc --noEmit (TypeScript 7 via the typescript7 alias) across the TS packages
pnpm lint              # oxlint over the repo (config: .oxlintrc.json)
pnpm vet               # sync docs + go vet ./...
pnpm sync:docs         # regenerate embedded framework docs
pnpm check:docs        # fail if embedded docs are stale
pnpm check:version     # fail if publishable package versions drift

# From packages/compiler:
go build ./...
go test ./...                      # full suite (includes examples/ integration)
go test -race ./internal/build ./internal/bundler   # concurrency-sensitive
KRATE_BUDGETS_UPDATE=1 go test ./internal/build -run TestOutputBudgets   # refresh per-route size budgets on purpose
go vet ./...
gofmt -l .                         # must be empty
go test ./internal/conformance     # parser conformance corpus (test262, Babel JSX)
go test ./internal/conformance -update   # re-baseline after parser fixes

# Browser conformance (install once with `pnpm exec playwright install chromium firefox webkit`)
KRATE_BROWSER=chromium go test ./internal/build -run 'TestBrowserConformance|TestTrimmedRuntimeBrowser' -v
```

`KRATE_REQUIRE_E2E=1` turns environment-missing test skips (Node, built runtime,
docs) into hard failures. CI sets it on all OSes. Browser conformance runs only
when `KRATE_BROWSER` is set; CI covers Chromium, Firefox, WebKit, and the
supported Preact versions.

The public compatibility matrix lives in
`packages/web/src/data/compat-matrix.json`; `pnpm sync:docs` regenerates
`packages/web/src/content/docs/guides/compatibility.md`. Run
`pnpm check:matrix` after changing it; supported rows must reference a Go test,
fixture, browser route, or CI job.

## CI

`.github/workflows/ci.yml` runs, on every PR/push:

- `go build`, `go vet`, `gofmt -l`, `golangci-lint` (config `.golangci.yml`).
- `go test -race` with coverage on ubuntu, plus a plain `go test ./...` matrix on
  macOS and Windows (both with `KRATE_REQUIRE_E2E=1`).
- A parser conformance step (`internal/conformance`, see its README) that
  appends the per-suite pass rate to the job summary; it fails if any case in
  `testdata/baseline.json` regresses.
- `pnpm run typecheck`, `pnpm run test:js`, `node scripts/sync-krate-docs.mjs
  --check`, `pnpm run check:matrix`, a 30s `gofmt`/docs gate, informational
  benchmarks, and 30s fuzzers (`FuzzLexer`, `FuzzParse`,
  `FuzzParseTypeScript`).
- Browser conformance in Chromium, Firefox, and WebKit, plus the minimum,
  intermediate, and workspace Preact versions.
- Jobs that build apps keep the icons fetched from the Iconify API between
  runs (`.github/actions/icon-cache-restore` and `icon-cache-save`, through
  `KRATE_ICON_CACHE_DIR`), so a rate limited API does not fail them. Add the
  pair to a new job that builds an app using `<Icon name="set:name">`.

`.github/workflows/release.yml` gates publishing on `go build/vet/test` and
`check:docs`, and syncs embedded docs before packaging binaries.

## Workflow

- New compiler/lexer/parser/bundler/renderer/CSS behavior ships with **Go unit
  tests** (and, where relevant, a fixture under `examples/`).
- New runtime or component behavior ships with a **Vitest** test
  (`packages/runtime/src/*.test.ts`, `packages/components/test/*.test.tsx`) - run
  `pnpm test:js`; run `pnpm typecheck` for any TS change.
- User-facing behavior changes update the docs under
  `packages/web/src/content/docs/`, then `pnpm sync:docs` + `pnpm check:docs`.
- Do not commit `dist/`, `.krate/`, or the generated embedded docs
  (`packages/compiler/internal/kratedocs/docs`).

## Conventions

- **Errors:** use `internal/diag` (a `Diagnostic` carries `file:line:col` +
  source + an actionable `Hint`). Prefer a specific hint over a bare error;
  in the parser use `p.errWithMsg(msg, hint)`.
- **Escaping:** all HTML/JS interpolation goes through `internal/escape`. Never
  build HTML/JS strings from raw user content.
- **Paths:** validate anything derived from content against the project root
  (`pluginapi.WithinRoot`).
- **Config:** new keys go in `internal/config` and are added to
  `knownTopLevelKeys`/`knownNestedKeys` in `validate.go` and parsed in
  `tsconfig.go`, so unknown-key warnings stay accurate.
- **Comments:** plain ASCII text only. No box-drawing separators (`----`),
  arrows (`->`), smart quotes, emoji, or mojibake; no decorative banner lines.
  Write short, meaningful comments; omit them when the code is self-evident.
- **Dependencies:** prefer the standard library and the single-binary story;
  avoid adding runtime dependencies.

## See also

- [Contributing](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [Krate docs](https://krate.js.org/docs/)
