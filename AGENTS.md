# Working on Krate JS

This guide covers the monorepo. The guides shipped to new applications live
under `packages/create-krate-app/templates/{react,krate}/AGENTS.md`.

## Start here

1. Read [entries.md](entries.md) for open reliability work, the latest
   measurements and the limits of the evidence. Check the current branch
   and diff before assuming that a historical finding still reproduces.
2. Pick the smallest fixture that reproduces the problem. Keep a failing
   case and compare the same input after the fix. For performance work,
   verify output before comparing elapsed time.
3. Update the matching entry with what changed, the check that passed and
   any remaining risk. Keep new regression tests near the implementation.
   Keep generated workloads, external comparison adapters, raw profiles
   and presentation material outside the checkout.

## Build and verify

Use the Go toolchain in `packages/compiler/go.mod` and the pnpm version in
`package.json`. Use Node 22 or later for the standalone controls. The root
package declares Node 20 as its minimum. From the repository root in a
POSIX shell, build the workspace and candidate CLI.

```sh
pnpm install --frozen-lockfile
pnpm build
scratch="$(mktemp -d)"
(cd packages/compiler && go build -o "$scratch/krate" ./cmd/krate)
"$scratch/krate" build examples
node scripts/collection-control.mjs "$scratch/krate" "$scratch/collections.json"
```

To compare with a saved pre-change binary, set `BASELINE` to its absolute
path and run the independent control from the same shell.

```sh
node scripts/standalone-control.mjs "$BASELINE" "$scratch/krate" "$scratch/standalone.json"
```

Use fresh report paths. Leave `KRATE_BINARY` unset when running the JS
package resolution tests. The external Strata fixtures are optional.
The two controls above run directly from this checkout.

## Reliability boundaries

- For collection edits, compare changed and unchanged routes, metadata,
  ordering and asset hashes against a clean build. Keep the JavaScript
  fallback for projections whose semantics are uncertain. Review the
  disk cache schema when changing persisted keys or records.
- For development changes, alternate writes and file replacements. Check
  the last revision on disk, over HTTP and in open tabs after both a good
  edit and a syntax repair. Measure waiting time separately from freshness.
  Keep readers protected while a rebuild replaces the output.
- For serving changes, verify streaming, nested requests, cancellation
  and request isolation. Record initial failures separately from retries.
- For output changes, check published bytes and file sets. Compare both
  encoded bytes and decoded contents. A successful retry alone cannot
  establish what another reader observed during a failed build.

## Architecture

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
  tsconfig/            @krate/tsconfig - shared tsconfig.json for apps
  eslint-plugin/       @krate/eslint-plugin - ESLint rules for signals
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
pnpm check:matrix      # verify compatibility claims and generated tables
pnpm check:roadmap     # verify roadmap consistency
pnpm check:release     # verify release metadata

# From packages/compiler:
go build ./...
go test ./...                      # full suite (includes examples/ integration)
go test -race -gcflags=all=-d=checkptr=0 ./internal/build ./internal/bundler
KRATE_BUDGETS_UPDATE=1 go test ./internal/build -run TestOutputBudgets   # refresh per-route size budgets on purpose
go vet ./...
gofmt -l .                         # must be empty
go test ./internal/conformance     # parser conformance corpus (test262, Babel JSX)
go test ./internal/conformance -update   # re-baseline after parser fixes

# Browser conformance (install once with `pnpm exec playwright install chromium firefox webkit`)
KRATE_BROWSER=chromium go test ./internal/build -run 'TestBrowserConformance|TestTrimmedRuntimeBrowser' -v
```

The race command matches CI. It disables checkptr for the translated
QuickJS code and keeps race detection enabled.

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

`.github/workflows/ci.yml` runs, on every PR and push: oxlint, the docs, matrix,
roadmap, version and release checks, `pnpm run typecheck`, `pnpm run test:js`,
and the install smoke tests (Linux, macOS, Windows, Alpine) with the Rust
compiler.

Both workflows run what a change can break (`scripts/ci-scope.mjs`): text alone runs
the lint job, and a merge runs nothing when its pull request passed with exactly the
same files. The slow jobs start after the lint and `cargo check` jobs. When a program
or test starts to read a file that the script calls text, change the script's lists.
Merging or closing a pull request stops its runs (`pr-closed.yml`).

`.github/workflows/rust-ci.yml` tests the compiler:

- Unit tests and the integration suites on Linux, Windows and macOS, with
  `KRATE_REQUIRE_E2E=1`.
- `scripts/rust-site-smoke.mjs` on the three systems and on Node 20 to 26: a
  site built, served, edited and deployed.
- Islands and hydration in Chromium, Firefox and WebKit, and on the minimum,
  intermediate and workspace Preact versions; 30s fuzzers.
- Each crate has one integration test binary, `tests/it/main.rs`, with a module
  per file: add a file there and a `mod` line, not a file in `tests/`. Run one
  with `cargo test -p krate-serve --test it streaming::`. The tests share a
  process, so none may set environment variables or the working directory.

The Go compiler's tests no longer run in CI; run them by hand when you change it.

- Rust jobs share compiled crates through one bucket
  (`.github/actions/rust-cache`, sccache on Cloudflare R2). Pushes to `rust`
  fill it, pull requests only read it, forks do without, and release builds never
  use it. Use the action in a new Rust job, with the workflow's debug level:
  other flags are other crates.
- Jobs that build apps read their icons from `.github/icons`
  (`.github/actions/icons`), not from the Iconify API. A job warns about an icon
  that is missing there: add it. Pair the action with `icons-check` in a new job
  that builds an app using `<Icon name="set:name">`.
- Rust, the fuzzer's nightly and its seed, and the Linux image are pinned: a new
  version is a change of its own, not a surprise in another one. Steps that
  download something run through `scripts/ci-fetch.sh`, which tries again. Tests
  never do: fix a test that fails now and then.

`.github/workflows/release.yml` publishes only a commit whose full `rust-ci.yml`
run passed, and syncs embedded docs before packaging binaries.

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

## Tests must not depend on time

A test fails only when Krate is broken, also on a machine that is five times
slower, busy, or has another clock.

- Wait for the event or the state itself, with a limit (60 s or more) that only a
  broken build reaches. `eventually`, `Dev::settle`, `Dev::events` (krate-dev),
  `gate()` and `read` (krate-serve) and `crates/krate-bundler/scripts/live.mjs`
  (browser drivers) do that.
- "Nothing happens" is shown by a later event that has to come after it, not by a
  sleep. `Dev::settle` writes a file and waits until the watcher tells of it: every
  earlier change has been handled by then.
- "This comes before that" is shown by holding the second back (`gate().close`)
  until the first is there, not by comparing times.
- Count requests, builds or calls, not seconds. One save may arrive as two changes:
  ask which pages were built again, not how many builds there were.
- A limit of Krate that is under test is checked from below; from above only by what
  ends the wait.
- A page is live after its HTML is there: `live(page)` before the first click.
- Servers take port 0 and say which one they got (`--port 0`, `PORT=0`). A port that
  was free a moment ago may be another test's by now.
- Two tests never share a directory, a port, an environment variable or the working
  directory.
- When a slow machine makes a test fail, ask first whether a visitor or developer
  with such a machine sees the same. Then the fix belongs in Krate, with a test that
  forces the timing.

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
