# Krate JS incremental builds and dev startup

14 December 2026 · Local macOS arm64 checks · Git base `2e5549e`

Both reported regressions passed their reproductions on the updated compiler. A Strata Extreme article edit now recompiles that article and reruns the route template. The dev server starts directly after site generation without a sleep or a redundant configuration restart in the tested cases.

## One edit on Strata Extreme

The paired run used fresh copies of the same generated site with 300 articles, 3,000 images, a 10,000-line article and 10,000 CSS rules. Each binary built its copy once, then rebuilt after the same 41-byte edit to the long article.

| Result for the body edit | Previous local CLI | Updated local CLI |
|---|---:|---:|
| Cache hits | 0 | 302 |
| Cache misses | 304 | 2 |
| Rebuild elapsed time | 6.152 s | 2.520 s |
| Files changed in the output comparison | 3 | 3 |

The local rebuild took 59% less time in this pair. This is a single observation under variable machine load. The repeatable result is the amount of work avoided. The only output changes were the edited HTML page and its Brotli and gzip copies. All 3,932 compared files matched between binaries on both builds. The per-build change journal is excluded from clean file comparisons because it encodes prior state. The separate collection control checks that journal against actual additions, deletions and changes.

The cache still enumerates routes each build, so an unchanged Extreme build has one template miss. The body edit changed exactly one of 303 cached page records. A title edit had four misses, covering the template, article and two listings. The schema change in the smaller fixtures correctly invalidated the full page cache.

## Changes to the compiler

- The previous page key included both the entire collection hash and the entire generated module. Static pages now record the collection inputs the compiler can establish from their imports and expressions. An exact slug lookup depends on the complete selected entry. A metadata list sees entry names, paths and frontmatter. A slug list displayed on a page depends on membership. A slug list used exclusively for route generation runs during enumeration.
- Real file digests remain available for cache publication and startup checks. The projected key is bound to the exact generated module. The cache schema changed from 12 to 13, so old page records are invalidated once. Existing module, layout and chunk caches retain full content checks.
- Uncertain cases keep broader invalidation. Examples include a layout or imported helper reading a collection, dynamic field access, a callback receiving an entire entry, several distinct slug lookups, and client or server code. All full builds still discover collections, validate schemas and run site-wide processing.
- Static-only route lists are now recreated and sorted on every build. Previously a reused builder could accumulate old routes and worker completion order could trigger a false startup-file change in the manifest.
- A regression case caught stale output in an early implementation when a layout used a collection without importing it. The final cache checks the other inputs before accepting a narrow key. Explicit and implicit layout cases both matched clean output.

## Dev startup

Krate records root configuration and environment file fingerprints before loading settings. After subscribing, the watcher compares them again along with the known local source files used by the initial build, including cache hits. It checks bytes before discarding delayed permission notifications. Changed, added or removed settings still trigger normal reload handling. Collection entries and public files use their own checks.

| Strata Field reproduction | Previous local CLI | Updated local CLI |
|---|---|---|
| Reapply unchanged permissions to settings and sources | 1 unnecessary restart | 0 |
| Reapply unchanged permissions to sources only | 1 extra full build | 0 |
| Change config during startup while preserving size and time | Unmeasured | Exactly 1 restart |

The immediate-start Field probe waited zero seconds between generating the site and launching the CLI. It then delivered all 15 article revisions before the next two-second save. There were 15 builds, 15 reload notifications, zero restarts and no invalid or regressive responses in 267 fresh HTTP requests. Median delivery was 370 ms and the slowest was 948 ms. These are HTTP readback times. A separate local Chromium test verified reload after a delayed event-stream subscription. The probe restored the article and verified process shutdown.

## Verification

| Check | Outcome |
|---|---|
| Compiler short suite | 4,080 tests and subtests passed, 116 skipped |
| Focused race detector | 28 tests run twice, 56 passes |
| Standalone reference comparison | 12 of 12 stages passed, including rejection and recovery |
| Collection control | 13 of 13 stages matched clean builds |
| Strata clean comparisons | Smoke 6 of 6, Field 6 of 6, Extreme 3 of 3 |
| Local Chromium delayed subscription | Passed |
| Compiler vet, formatting, repository lint, docs, version and compatibility checks | Passed |

The suites overlap. The collection control includes two collections, cross-entry reads, direct lookups, layouts, feeds, search, sitemaps, generated declarations, additions, removals, renames, order changes and same-size edits with preserved timestamps. It also matched the previous cache with just the route manifest correction applied. All Strata input and output hashes matched the prior hardening run. Quality checks showed zero errors and the same 0, 3 and 6 duplicate-description warnings in Smoke, Field and Extreme respectively.

Run `pnpm test:collections <candidate-cli> [new-report.json]` and `pnpm test:standalone <reference-cli> <candidate-cli> [new-report.json]` from the repository root. The checks use disposable sites. Local test binaries use the same 0.5.1 compatibility label and are identified by SHA-256 in the accompanying evidence. Package versions did not change.

## Scope

The [branch handoff](../../HANDOFF.md) describes the checkpoint and local commands. The tests were recorded before the commits. Long-duration testing, other platforms and downstream integration remain outside the standalone checks. Complex content reads can still cause broader rebuilding by design.
