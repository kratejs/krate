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

Use the Rust version in `Cargo.toml`, pnpm from `package.json` and Node 22
or later for the standalone controls. Run from the repository root.

```sh
pnpm install --frozen-lockfile
pnpm build
cargo build --release -p krate-cli
candidate="$PWD/target/release/krate-rs"
"$candidate" build examples
scratch="$(mktemp -d)"
node scripts/collection-control.mjs "$candidate" "$scratch/collections.json"
```

For a comparison, set `BASELINE` to a saved binary's absolute path and run
`node scripts/standalone-control.mjs "$BASELINE" "$candidate" "$scratch/standalone.json"`.
Use fresh report paths. Leave `KRATE_BINARY` unset for JS resolution tests.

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

The released CLI, compiler, server and native shell are Rust crates.
The deprecated Go compiler in `packages/compiler` is no longer released.
Go API routes still use its `goext` helpers. The Go SDK for native hosts
lives in `packages/native`.

- `crates/krate-cli` dispatches commands. `krate-config` reads project settings.
- `krate-frontend` parses with Oxc. `krate-bundler`, `krate-ir`, `krate-renderer`
  and `krate-css` compile pages. `krate-build` writes the site.
- `krate-dev` watches projects. `krate-serve` serves builds and runs JS on
  Node by default or on Bun, Deno or embedded Opon.
- `krate-native*` and `krate-shell` build and run desktop apps.
- `packages/runtime`, `packages/components` and `packages/core` contain the
  browser runtime, components and npm CLI wrapper. `packages/web` is the docs site.

## Commands

```sh
cargo test --workspace
rustfmt --edition 2024 --config skip_children=true <files you changed>
pnpm test:js
pnpm typecheck
pnpm lint
pnpm sync:docs
pnpm check:docs
pnpm check:matrix
pnpm check:roadmap
pnpm check:version
pnpm check:release
```

The root `pnpm test` and `pnpm vet` still invoke Go. Use Cargo for Rust tests.

The public compatibility matrix lives in
`packages/web/src/data/compat-matrix.json`; `pnpm sync:docs` regenerates
`packages/web/src/content/docs/guides/compatibility.md`. Run
`pnpm check:matrix` after changing it; supported rows must reference a test,
fixture, browser route, or CI job.

## CI

For a desktop test report follow [TESTING.md](TESTING.md). Use the local
reporter, label agent runs and review the draft before any authorized posting.
The Windows GPUI preview checks the opt-in backend on relevant dev pushes.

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
  (`.github/actions/rust-cache`, sccache on Cloudflare R2). Pushes to `dev`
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

- New compiler/lexer/parser/bundler/renderer/CSS behavior ships with **Rust unit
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

- **Errors:** use `krate-diag` with a source location and actionable hint.
- **Escaping:** use the escaping helpers in `crates/krate-diag/src/escape.rs`.
- **Paths:** validate paths derived from content against the project root.
- **Config:** update the model, parsing, validation and schema in `crates/krate-config`.
- **Comments:** plain ASCII text only. No box-drawing separators (`----`),
  arrows (`->`), smart quotes, emoji, or mojibake; no decorative banner lines.
  Write short, meaningful comments; omit them when the code is self-evident.
- **Dependencies:** prefer the standard library and the single-binary story;
  avoid adding runtime dependencies.

## See also

- [Contributing](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [Krate docs](https://krate.js.org/docs/)
