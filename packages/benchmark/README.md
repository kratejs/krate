# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> Benchmarks

Build time, page size and server speed of Krate and other frameworks. Private, never published.

[![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Results](https://krate.js.org/docs/guides/benchmarks/) · [Page load of migrated apps](https://krate.js.org/docs/guides/migration-page-load/)

## Quick start

```bash
# full build + API matrix (installs dependencies on first run)
pnpm --filter @krate/benchmark bench

# individual commands (run from packages/benchmark)
node src/run.mjs build            # build-time only
node src/run.mjs api              # API throughput only
node src/run.mjs ssr              # SSR page throughput only
node src/run.mjs report           # print latest.md to stdout
node src/run.mjs publish          # copy the latest full run into packages/web
node src/run.mjs --help           # commands and options
```

The same commands exist as package scripts: `bench` (all), `bench:build`,
`bench:api`, `bench:ssr`, `report` and `publish`.

## What's measured

1. **Build time** - a cold production build of a single page (reactive counter +
   a 100-item list) across Krate, Next.js, Vite + React, Astro, SvelteKit, and
   Remix. Krate's fixture uses a TypeScript API route (mirroring Next.js's route
   handler). Dependencies are installed once; the median of N timed runs is
   reported, along with the emitted output size and two JavaScript figures:
   - **JS loaded by the page** (the headline): after the last timed build, the
     harness serves the result (static files for Krate, Vite, Astro and
     SvelteKit; `next start` for Next.js; `remix-serve` for Remix), loads `/`
     cold in headless Chromium (Playwright, cache off), records every JavaScript
     response and gzips each body at level 9. It is the median of 3 loads after
     a warm-up and includes everything the page requests and nothing it does not.
     It needs Playwright with Chromium (`pnpm exec playwright install chromium`);
     without it the column is empty and `publish` refuses the run.
   - **Emitted client JS**: the gzip size of every JavaScript file the build
     wrote (Krate: `dist` without `dist/.krate`; Next.js: `.next/static`;
     Remix: `build/client`; the others: their whole output directory). It counts
     chunks the page never requests, so it is not what a visitor downloads.

2. **API throughput** - `GET /api/json` served by Krate's **Go API routes**
   (the compiled Go sidecar hit directly, and the same route through
   `krate serve`, the normal path), Krate's **TypeScript API routes** (through
   `krate serve` on the embedded engine Opon, on one Node worker, and on
   eight Node workers), and a Next.js route handler on a single `next start`
   process - plus two baselines: a plain Node `http` server and a plain Go
   `net/http` server. Process counts are part of each row's name; only compare
   rows with the same count. Each server is warmed up and load-tested
   with a fixed concurrency of keep-alive connections; requests/second and
   p50/p99 latency are reported.

3. **SSR page throughput** - a streaming page whose only dynamic content is one
   **runtime-tier component**, rendered in process with Opon or on a clustered Node or Bun sidecar. A
   `--connections` sweep (e.g. `16,64,256`) reports requests/sec per level so
   scaling is visible.

4. **Page load on migrated apps** (`src/pageload.mjs`) - the same pages of an
   app served by Next.js and by its Krate migration, loaded cold in headless
   Chromium with the network and CPU throttled through the DevTools protocol.
   It reports first and largest contentful paint, the time the last request
   finished, blocking time after first paint, and transferred bytes by type,
   as the median of N loads. See [Page load on migrated apps](#page-load-on-migrated-apps).

> **Note on installs:** dependencies are installed with `--ignore-scripts`
> (lifecycle scripts are not needed by any fixture), which also avoids npm
> 11.16+ / 12 script-blocking (`EALLOWSCRIPTS`). Next.js fixtures declare their
> TypeScript devDependencies explicitly so `next build` never triggers its own
> nested package install.

## Prerequisites

- **Node.js 20+** (runs the harness and the JS fixtures)
- **Rust and Cargo** (release build of krate-cli)
- **Go** (the Go API sidecar and baseline)
- **bun** (optional) - required only for the `krate-ssr-tsx-bun` SSR target
- Network access on the first run (dependencies for every fixture are installed
  automatically). The SSR fixtures link the monorepo `@krate/runtime`, so run
  `pnpm build` at the repo root once before benchmarking.

## Browser measurements

After the full framework run, use its existing production builds for a mobile
counter comparison. The separate 3D test uses Chromium with SwiftShader.
Run these commands in `packages/benchmark` with the Rust CLI built in release mode.
Use the .exe suffix on Windows.

```sh
node src/counter-load.mjs
node 3d/run.mjs run --runs 3 --warmup 15 --frames 60 --krate "$PWD/../../target/release/krate-rs"
node 3d/run.mjs report
node src/save-browser-results.mjs
node ../../scripts/sync-benchmarks.mjs
```

The counter uses five cold loads of each server with a throttled mobile
profile. These fixtures are separate from the historical migrations. The
3D report omits process memory where Linux /proc counters are unavailable.

## Publishing scores

After a full, unfiltered `node src/run.mjs all` on a quiet machine, run
`node src/run.mjs publish`. It writes `packages/web/src/data/benchmarks.json`
(the one source for every score the site shows: the landing page reads it, and
`scripts/sync-benchmarks.mjs` turns it into
`packages/web/src/content/docs/guides/benchmarks.md`). It refuses filtered or
partial runs. CI fails when the docs page no longer matches the data file. The
results meta records the commit and whether `crates`, `packages/compiler`, `runtime` or
`benchmark` had local changes (`-dirty`).

## Options

| Flag | Description |
|------|-------------|
| `--filter <id>` | Run one target: `krate`, `nextjs`, `vite`, `astro`, `sveltekit`, `remix`, `krate-go`, `krate-go-serve`, `krate-ts`, `krate-ts-node`, `krate-ts-node-8`, `krate-ts-scriptc` (experimental, needs scriptc and clang; skipped with a warning without them), `node-http`, `go-nethttp`, `krate-ssr-tsx-node`, `krate-ssr-tsx-bun`, `krate-ssr-tsx-opon` |
| `--runs N` | Build timing runs (default `3`) |
| `--duration ms` | Load-test duration (default `5000`) |
| `--connections N` | Load-test concurrency; a comma list sweeps the SSR test (e.g. `16,64,256`) |
| `--client-workers N` | autocannon worker threads driving the load (default `min(4, max(1, cpus/3))`; `1` = single process). Reduced to the largest count that divides `--connections` evenly. The built-in fallback client (used when autocannon is missing) is always single-process |
| `--pm <name>` | Installer for fixture dependencies: `npm`, `pnpm`, `yarn`, or `bun` (default: the package manager that launched the script, else `npm`) |

## Methodology

- **Fair comparison** - the Krate CLI is rebuilt at the start of every run
  with Cargo in release mode unless you set KRATE_BIN. The compiler build is excluded from fixture times.
- **Source runtime** - the Krate fixtures link this checkout's `@krate/runtime`
  (build it first with `pnpm build`) rather than an npm release, and their
  config needs no `@krate/core`. The Go API fixture resolves the Go helper
  module through a `replace` to `packages/compiler`, so it benchmarks source.
- **Cold builds** - before every timed build the harness removes the
  framework's output directory and build caches (`.next` incl. its cache,
  `node_modules/.vite`, `node_modules/.astro`, `.svelte-kit`, Krate's `.krate`).
  Installed dependencies are kept; removal and SvelteKit's `svelte-kit sync`
  are not timed.
- **Load generator** - one autocannon process saturates near 20k req/s, which
  would cap fast servers, so autocannon runs with several worker threads
  (`--client-workers`; recorded in the results meta and the report). Use
  `--client-workers 1` for the old single-process behavior.
- **Clean tree** - runs do not leave tracked or untracked files behind: Krate
  fixtures have no npm dependencies, the Go baseline binary is written to a
  gitignored `.bin/`, and the other fixtures commit their lockfiles.
- **Stable samples** - the median of several runs is reported to reduce noise;
  each API server is warmed up before the timed window. When `autocannon` is
  installed (a devDependency), it drives the load test; otherwise a built-in
  keep-alive client is used.
- **Apples-to-apples payload** - every API endpoint returns the same
  `{"message":"hello","id":42}` JSON body.

## Fixtures

Each framework has a minimal, committed fixture under `fixtures/`:

```
fixtures/
  krate/        Krate site with a signal counter + a TypeScript API route
  krate-go/     Krate site with a Go API route (for the API throughput benchmark)
  krate-ssr-tsx/ Krate streaming page with a runtime-tier TSX component (SSR benchmark)
  next/         Next.js app router with a client counter + a route handler
  vite/         Vite + React SPA
  astro/        Astro static site
  sveltekit/    SvelteKit static site
  remix/        Remix (Vite) app
  node-http/    Node http baseline (API)
  go-nethttp/   Go net/http baseline (API)
```

## Output

```
results/
  latest.md    Markdown report (tables)
  latest.json  Raw results with toolchain + hardware metadata
```

`results/` is gitignored; only `publish` moves scores into the tree.

## Other benchmarks

Two manual benchmarks live in subfolders and are not part of `run.mjs`:

- [`3d/`](3d/README.md) - one 3D scene on `@krate/3d` and `@krate/three`.
- [`native/`](native/README.md) - Krate Native against Electron and Tauri.

## Disclaimer

Absolute numbers depend heavily on the machine, toolchain versions, and
OS. Treat them as relative comparisons, not fixed facts, and re-run on your own
hardware before drawing conclusions.


## Page load on migrated apps

`src/pageload.mjs` does not build or start anything: you start the two
production servers yourself and name them in a config file.

```bash
# In the original app:        next build && next start -p 3001
# In a copy of it:            krate migrate nextjs --apply && krate build && krate start --port 3002
node src/pageload.mjs --config pageload.example.json --out results/pageload.json --runs 5
```

The config (see `pageload.example.json`) has:

- `profiles`: the network conditions to measure under. `rttMs` is the round
  trip added to every request, `downKbps`/`upKbps` the throughput, and
  `cpuSlowdown` the CPU throttling rate. The `lighthouse-mobile` values are
  Lighthouse's mobile preset. A profile with `lat`/`lon` is a visitor city; its
  `rttMs` should come from a published measurement to the server's region.
- `apps`: for each app, the `pages` to load and the base URL of each target
  under `targets`. The other fields (`name`, `kind`, `repo`, `commit`,
  `changes`) are copied into the output for the page that presents it.

What the numbers are, and are not:

- Every load uses a new browser context with the cache disabled, a
  412 x 823 mobile viewport, and one discarded warm-up load per target.
- Within each profile the targets take turns, and the order flips every run, so
  other load on the machine falls on both alike. Each page row records the
  machine's 1-minute load average while it was measured (`loadAverage`).
- DevTools throttling adds the round trip to each request after its headers
  arrive. It does not model connection setup (DNS, TCP, TLS), which would add
  the same delay to both targets, and the browser's own time-to-first-byte does
  not include it, so that metric is not reported.
- "Fully loaded" is when the last request finished, after one second with no
  network activity.
- Both servers run on the machine that runs the browser. A CDN in front of
  either would shorten the trip for static pages.

The run the docs site shows on [Why use Krate?](https://krate.js.org/why/) is
published in `packages/web/src/data/migration-pageload.json`.
