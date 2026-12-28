# AGENTS.md

Guidance for contributors working on the Krate monorepo. This is the framework
repository, not an application workspace. The guides shipped to new projects are
`packages/create-krate-app/templates/app/AGENTS.md` and
`packages/create-krate-docs/templates/docs/AGENTS.md`; keep them consistent with
their templates and the supported framework behavior.

## Architecture and source map

Krate is a Go-native web framework. The compiler emits HTML/CSS/JS from TSX/JSX
and hydrates interactivity with `@krate/runtime` signals. It also supports
SSR/ISR/streaming and JS/Go API sidecars. Config evaluation uses esbuild and
embedded QuickJS; server features can require Node, Bun, Deno, or Go.

React source compatibility is lowered by compiler transforms and runtime
helpers. Server-rendered client islands can use Preact. The supported surface
is recorded in `packages/web/src/data/compat-matrix.json` and the React guide;
do not assume full React or Next.js parity.

```
packages/
  compiler/            Go compiler and CLI
    cmd/krate/         CLI commands and flag parsing
    ast/               Public AST types
    pluginsdk/         Public Go plugin SDK
    internal/          Compiler and server implementation
  runtime/             @krate/runtime: signals, DOM, router, server rendering
  components/          @krate/components: TSX component library
  core/                @krate/core: npm CLI wrapper and binary resolution
  plugin/              @krate/plugin: TypeScript plugin authoring API
  base-docs-theme/     @krate/base-docs-theme: default docs theme
  web/                 Docs website; framework docs in src/content/docs/
  create-krate-app/    App scaffolder and templates
  create-krate-docs/   Docs scaffolder and templates
  benchmark/           Cross-framework benchmark harness and fixtures
examples/              Framework demos and integration-test app
scripts/               Docs sync, platform packaging, version tooling
```

Inside `packages/compiler/internal/`:

- `lexer`, `parser`, `astprint`, `astjson`: language front end and AST tooling.
- `bundler`, `resolver`, `annotator`, `reactive`: imports and source transforms.
- `css`, `csssignals`, `irtree`, `renderer`: CSS, typed rendering IR, codegen.
- `build`: build/dev/serve orchestration, routing, hydration, SSR/API sidecars,
  server actions.
- `config`, `jseval`, `jsruntime`: configuration and embedded JS evaluation.
- `check`, `diag`, `escape`, `plugin`/`pluginapi`, `mcp`, `deploy`: quality
  gates, diagnostics, output safety, plugins, agent tooling, deployment.
- `migrate`: Next.js scan/plan, rewrites, apply, backup, and rollback.
- `conformance`: parser corpus and baseline regression checks.

## Setup from a clean checkout

Use the Go version in `packages/compiler/go.mod` (currently 1.26.1), the pnpm
version in root `package.json` (currently 11.9.0), and Node 22 to match the main
CI jobs. Package manifests declare Node >=20.
`generateStaticParams` executes bundled ESM on the configured JS runtime.

From the repository root, in this order:

```sh
pnpm install --no-frozen-lockfile
pnpm sync:docs
pnpm -r --filter '!@krate/web' --filter '!@krate/benchmark' build
```

The install flag matches the current workflows; review any lockfile changes.
Workspace links and built `dist/` exports are required by the examples config
and integration tests. `pnpm test` does not build these prerequisites for you.

`pnpm dev` runs the checkout's Go compiler against `examples/`. For a docs-site
smoke test using that compiler, run from `packages/compiler`:

```sh
go run ./cmd/krate build ../web
```

`pnpm build` syncs docs and runs recursive package builds, including the docs
site; it does not rebuild the Go compiler. The npm wrapper may select an
installed platform binary. To test the wrapper with a source-built compiler,
build `go build -o ../core/bin/krate ./cmd/krate` from `packages/compiler` and
set `KRATE_BINARY` to that binary's absolute path (`krate.exe` on Windows).

## Commands and validation

From the repository root:

```sh
pnpm dev               # source compiler dev server for examples/
pnpm build             # docs sync and recursive package/site builds
pnpm test              # docs sync, JS tests, then Go tests
pnpm test:compiler     # docs sync and verbose Go tests
pnpm test:js           # package Vitest suites (runtime and components)
pnpm typecheck         # runtime/components/core/plugin/web TypeScript checks
pnpm vet               # docs sync and Go vet
pnpm sync:docs         # regenerate compiler-embedded docs and compatibility page
pnpm check:docs        # check embedded docs against source
pnpm check:matrix      # validate matrix evidence and generated compatibility page
pnpm check:roadmap     # validate roadmap and v1 gate consistency
pnpm check:version     # check publishable-package version alignment
```

After setup, from `packages/compiler`:

```sh
go build ./...
go vet ./...
gofmt -l .             # should print no paths
KRATE_REQUIRE_E2E=1 go test ./...
go test -race -gcflags=all=-d=checkptr=0 -p 2 -timeout 20m ./internal/build ./internal/bundler
```

The race command follows CI's QuickJS workaround: disable `checkptr`, retain
race detection, and limit package concurrency. CI runs it across `./...` with
coverage.

`KRATE_REQUIRE_E2E=1` makes missing prerequisites handled by `requireE2E` fail
instead of skip; inspect other explicit skips separately.
Browser suites additionally require `KRATE_BROWSER` and installed Playwright
browsers. From the repo root install them once:

```sh
pnpm exec playwright install chromium firefox webkit
```

Then, from `packages/compiler`:

```sh
go test ./internal/conformance -run TestConformance
go test ./internal/migrate
KRATE_REQUIRE_E2E=1 KRATE_BROWSER=chromium go test ./internal/build -run 'TestBrowserConformance|TestMigratedNextAppBrowser' -count=1 -v
```

Use Firefox/WebKit too when changing browser behavior. See
`internal/conformance/README.md` for parser corpus details; use `-update` only
after reviewing parser changes, not to hide regressions.

## Next.js migration work

The CLI is `cmd/krate/migratecmd.go`; implementation and unit tests live in
`internal/migrate/`. Read
[Migrating from Next.js](packages/web/src/content/docs/guides/migrating-from-nextjs.md)
and the CLI guide for supported rewrites and manual follow-up. From
`packages/compiler`, using a disposable Next.js fixture:

```sh
go run ./cmd/krate migrate nextjs /path/to/next-app --json
```

This plans without changing project files. `--report <path>` explicitly writes
a report even during a dry run. `--apply` writes the plan; conflicts require
`--force`. `--update-package` includes package.json scripts/dependencies and
therefore usually conflicts with that existing file. Review the plan and its
manual items before applying; keep the original Next.js source and dependencies
until the migrated app has been verified.

Each apply records backups and a manifest under
`.krate/migrate/nextjs-<timestamp>/`. `krate migrate rollback <backup-dir>`
restores overwritten files, removes newly created files, and removes the backup
directory after success. Test scan/no-write behavior, conflicts, apply/rollback,
path containment, and unsupported-pattern reports when changing the migrator;
use `TestMigratedNextAppBrowser` for end-to-end migration behavior.

## Change workflow

- Inspect the branch and working-tree status before editing; preserve existing
  changes and keep the diff focused. Use this checkout's manifests, workflows,
  and source as the authority when branches differ.
- Add Go tests for compiler, renderer, routing, CSS, and server behavior; use
  an `examples/` fixture when integration coverage is needed. Keep typed IR
  boundaries intact. Add Vitest coverage for runtime/component behavior and
  run `pnpm typecheck` for TypeScript changes.
- Edit framework docs in `packages/web/src/content/docs/`, then run
  `pnpm sync:docs` and `pnpm check:docs`. Review scaffolded guides when changing
  setup, routing, runtime APIs, or template scripts.
  Matrix changes also require `pnpm check:matrix`; roadmap changes require
  `pnpm check:roadmap`. Edit the matrix JSON and regenerate compatibility.md
  with `pnpm sync:docs` rather than editing that generated page.
- Run checks relevant to the change and report commands, failures, and skipped
  coverage. A build does not replace TypeScript checking or browser validation.
- Generated files include `dist/`, `dist-platform/`, `.krate/` artifacts,
  `krate-env.d.ts`, `krate-content.d.ts`, Go workspace files, and embedded docs
  under `packages/compiler/internal/kratedocs/docs/`. Follow `.gitignore`,
  including its exceptions for `.gitkeep` and root `.krate/mcp.json`.

## Conventions

- Use `gofmt` for Go and follow local TypeScript formatting. Prefer signals and
  plain functions for native runtime code; compatibility behavior belongs with
  its existing transforms, runtime helpers, and tests.
- Errors use `internal/diag` with file/line/column and an actionable hint;
  parser errors use `p.errWithMsg(msg, hint)`.
- Route HTML/JS interpolation through `internal/escape`. Validate content-derived
  paths against the project root with the appropriate `pluginapi` helpers;
  use symlink-aware checks where required.
- Config changes start in `internal/config`. Update validation's
  `knownTopLevelKeys`/`knownNestedKeys`, check the parsing path in `tsconfig.go`,
  and add coverage for recognized and unknown keys. Some keys need custom
  parsing; others use its JSON fallback. Update the public config types in
  `packages/core/src/` and docs when applicable.
- Code comments use plain ASCII, explain intent, and stay short. No decorative
  banners, box drawing, arrows, smart quotes, emoji, or mojibake.
- Prefer the standard library and existing dependencies; preserve the native
  compiler and small-runtime architecture.

## CI and releases

Read `.github/workflows/ci.yml` for exact commands. It runs on pull requests
and pushes to `main`/`dev`: Go build/vet/format/lint, Linux race tests and
coverage, macOS/Windows Go tests, JS builds/typechecks/Vitest, docs sync checks,
informational benchmarks, and 30-second lexer/parser fuzz runs.
It also checks the matrix, roadmap, versions, and parser corpus; runs HTML
minifier fuzzing; tests Node 20/22 and Bun/Deno sidecars; and runs browser
conformance, React differential/app suites, and a Preact version matrix.
The React differential job sets `KRATE_REACT_EXIT=1` to enforce reviewed
divergences in `internal/build/testdata/reactbrowser/divergences.json`.

`.github/workflows/release.yml` runs on `v*` tags. It synchronizes versions via
`scripts/set-version.mjs`, builds packages, syncs docs, gates on Go
build/vet/test and docs consistency, generates `dist-platform/`, publishes npm
packages, tags the Go module, and creates the release. See
`scripts/build-platform-packages.mjs` for packaging details.
Release verification also checks matrix, roadmap, and version consistency.

## References and maintenance

- [Contributing](CONTRIBUTING.md) and [Security policy](SECURITY.md).
- [CLI](packages/web/src/content/docs/cli.md),
  [configuration](packages/web/src/content/docs/reference/config.md), and
  [React compatibility](packages/web/src/content/docs/guides/react-compatibility.md).
- [Krate docs](https://krate.js.org/docs/).

Update this guide with changes to package boundaries, setup, scripts, generated
outputs, or CI. Keep branch-specific features and commands on the branches that
implement them; this guide is an entry point, not a copy of every feature guide.
