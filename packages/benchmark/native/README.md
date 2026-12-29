# Native shell benchmark

Krate Native, Electron and Tauri v2 running the same small app (a list of 100
items and a button that calls host code). The harness builds each app, runs it
N times and measures cold start (spawn to first contentful paint), idle memory
over the whole process tree, installer sizes and on-disk size.

```sh
node packages/benchmark/native/bench.mjs --runs 5 --idle 5   # Linux: under xvfb-run -a
```

Options:

| Flag | Description |
|------|-------------|
| `--runs N` | Runs per app (default `5`) |
| `--idle N` | Seconds between first paint and the memory sample (default `5`) |
| `--apps a,b` | Subset of `krate`, `electron`, `tauri` (default all three) |
| `--out DIR` | Output directory (default `packages/benchmark/native/results`) |
| `--skip-build` | Reuse the apps built by an earlier run |
| `--no-package` | Skip building installers (no installer sizes) |

The harness builds the Rust CLI and desktop shell in release mode. Set `KRATE_BIN` to use an existing CLI with a matching shell alongside it.

Needs Cargo, Node.js, Go and the Krate Native toolchain for the host OS, plus
Electron's and Tauri's own prerequisites (for Tauri, a Rust toolchain). Memory
is read with `packages/native/cmd/krate-memtree`.

Results go to `results/native-bench-<os>-<arch>.{json,md}` (gitignored).
Method, caveats and numbers are in the
[Native benchmarks](https://krate.js.org/docs/native/benchmarks/) docs page.
CI does not run it.

The three apps are standalone, not pnpm workspace packages: `krate/` links
`@krate/*` from the monorepo at build time, `electron/` and `tauri/` are
installed with `npm ci` from their own lockfiles (versions are pinned).
