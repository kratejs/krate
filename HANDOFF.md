# Krate JS reliability handoff

14 December 2026 · Branch `review/krate-reliability` · Base `2e5549ed4ec524a566ba74f6b56ee9627b5cfa97`

The [implementation commit](https://github.com/kratejs/krate/commit/01ce96f71c23ac8b7c1df75b555317bf1f5a6466) contains the source, tests and CLI controls. The next commit adds this handoff and the [report index](docs/reliability/README.md). The fixes are already in the branch. Measurements marked uncommitted describe when the original checks ran. No package version changed.

## What is ready

- [Incremental builds and startup](docs/reliability/Incremental.md) covers the most recent work. The Extreme single-article edit moved from 304 misses to 302 hits and two misses. A route template still enumerates all paths. The generated files matched clean builds. On an immediate start, 15 saves yielded 15 builds and 15 reloads with no extra restart.
- [Earlier hardening](docs/reliability/Hardening.md) covers cache publication, reload delivery, rendering, plugins, diagnostics, runtime and native views. [Phase 2](docs/reliability/Phase-2.md) describes the optional JSX source plan and macOS constraint fix.
- Local macOS checks included 4,080 compiler tests and subtests passing in short mode, 116 skipped, 28 focused tests twice under the race detector, and 13 collection comparisons. The [evidence](docs/reliability/Incremental-evidence.json) separates these runs. This branch has no release or pull request. The repository CI workflow does not run on an ordinary push to this branch.

## Reproduce the focused checks

Run from the repository root with Go 1.26.1, Node 22.18 or newer and pnpm 11.9.0. The CLI label below allows comparison with the previously tested binaries. Identify builds by commit and binary hash.

```sh
pnpm install --frozen-lockfile
pnpm sync:docs
pnpm -r --filter '!@krate/web' --filter '!@krate/benchmark' build
KRATE_CHECKS="$(mktemp -d)"
export KRATE_CANDIDATE="$KRATE_CHECKS/krate"
(
  cd packages/compiler
  go build -ldflags '-X main.version=0.5.1' -o "$KRATE_CANDIDATE" ./cmd/krate
  go test -count=1 ./internal/build -run '^Test(PageContent|DevWatchDelayedStartup|DevWatchConfigBefore|DevWatchWarmStartup|StaticOnlyRoutesStable)'
)
pnpm test:collections "$KRATE_CANDIDATE" "$KRATE_CHECKS/collections.json"
```

For the broader comparison, set `KRATE_REFERENCE` to a separately built baseline CLI and run `pnpm test:standalone "$KRATE_REFERENCE" "$KRATE_CANDIDATE" "$KRATE_CHECKS/standalone.json"`. The 12-stage control compares inputs, diagnostics and artifacts, including validation failure and recovery. Choose unused report paths on each run. For the short compiler suite run `go test -short ./...` from `packages/compiler`.

## Where to resume

1. Preserve standalone correctness independently of consumer apps. Start at [page_content.go](packages/compiler/internal/build/page_content.go), [diskcache.go](packages/compiler/internal/build/diskcache.go) and [the page-cache regression cases](packages/compiler/internal/build/page_content_test.go). Keep uncertain layout, helper, dynamic and multi-entry reads on full invalidation until clean builds prove safe reuse.
2. For watcher changes, start at [dev_startup.go](packages/compiler/internal/build/dev_startup.go) and [its tests](packages/compiler/internal/build/dev_startup_test.go). Verify an immediate launch, edit during startup, delayed unchanged events and a real same-size edit with a preserved timestamp.
3. The [open checks](docs/reliability/Krate-backlog.md) include dynamic SSR asset delivery. Long-duration testing, other platforms and installed builds were deferred. Treat the performance measurements as local observations.
