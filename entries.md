# Krate JS reliability and performance register

Updated 15 December 2026. This snapshot covers the compiler changes based on
`d39e93b`. See [AGENTS.md](AGENTS.md) for local checks. Keep the original IDs
when updating a finding. The K01–K12 findings and the 80 coverage scenarios
use separate numbering. In particular, scenario K5 concerns images and
finding K05 concerns navigation.

## Work to pick up next

### 1. K09 · Readers stall during full development rebuilds

During 24 alternating writes, the longest HTTP reads took 5.24 and 5.59
seconds in two runs. The final reads were fresh. Start in
[dev.go](packages/compiler/internal/build/dev.go). Measure time spent waiting
for the build lock separately from compilation and file reads.

- Try building a new output generation while serving the last complete one.
  Publish only after validation. Keep the previous chunks available to
  in-flight readers and retain the last good output after a failed build.
- Repeat concurrent reads during atomic saves, syntax errors and recovery.
  Proposed target on the same fixture is no read above 1.5 seconds, no
  mixed generations or missing chunks, and fresh output after the last save.
  Keep synchronization in place until the replacement passes the race tests.

### 2. K07 · A single large collection still costs too much

The 5,000-article comparison below peaked at 13.95 GiB sampled process-group
RSS. In a separate diagnostic build, static parameters took 36.74 seconds,
public assets 7.39 and manifest work 5.32. GC marking accounted for about
32% of CPU samples.

- Profile allocations and count collection traversals per page in
  `InlineContent`, `foldContentMapReceiver`, `pageBindingSources` and
  `countIdentifier`. Repeated traversal is a hypothesis. Check the
  [parameter path](packages/compiler/internal/build/generatestaticparams.go)
  before expanding the fast path.
- Compare one collection and twelve collections at the same article count.
  Record cold, single edit, unchanged and high-fanout builds plus peak RSS.
  Require matching clean output, correct invalidation and repeatable time
  and memory improvements before closing.

### 3. K5 · Obsolete image variants reach the output

The warm build matched 995 expected artifacts but also copied two old PNGs
and one metadata file into `_krate/images`. Investigate `copyImageCacheToOut`
in the [image pipeline](packages/compiler/internal/build/image.go). Track
reachable variants across fresh pages, cache hits, layouts and SSR. After
replacing and deleting source images, compare the complete warm and clean
file lists and digests. Check every referenced variant still loads.

### 4. M2 · Interrupted cache writes leave temporary files

Killing the compiler before rename left an unused sibling file. Restart and
subsequent hits succeeded. Test interruption on both sides of publication
with a concurrent writer. Reclaim only abandoned files. Verify active
writers survive, the previous or new complete record is readable and
repeated interruptions do not grow the directory indefinitely.

### Deferred validation

| ID | Evidence still needed |
| --- | --- |
| P1 | Run an eight-hour development session with periodic edits and freshness probes. Record stalls, errors and recovery. |
| P2 | Run thousands of incremental builds and compare sampled output with clean builds. Include deletion and renames. |
| P3 | Exercise sustained browser navigation, remounts and reconnects. Track listeners, retained objects and graphics resources. |
| P4 | Measure memory and disk retention across repeated workloads, idle periods and restarts. Check whether usage stabilizes. |
| P5 | Install packaged releases on macOS, Linux and Windows. Verify startup, watch events, paths, permissions and production output. |

## Changes verified in bounded runs

The original investigation recorded 12 findings. Eleven passed their
specific checks, including a fixture correction. K09 remains open and K07
still needs scaling work. The separate coverage register reached 75 of 80
bounded passes after 19 checks closed 17 partial scenarios. P1–P5 remain
deferred. The large run passed 49 groups. The standalone and collection
controls passed 12 and 13 stages respectively. These counts overlap.

Regression tests live in [build](packages/compiler/internal/build) and
[css](packages/compiler/internal/css). The large generated Strata project,
comparison adapters and raw results are maintained outside this repository.

| ID | Change and evidence | Regression anchor or limit |
| --- | --- | --- |
| K01 | Reconcile recently changed paths and retain parsed content digests. Nine 500-write runs converged and recovered from syntax errors. | `TestDevWatchMissedSourceReplacements`, `TestDevSourceRotation`, `TestDevContentRemembersAllParsedFiles`. Rechecks are bounded. |
| K02 | Apply CommonJS interop to explicit linked .cjs entries. Linked and copied controls passed. | `TestLinkedCommonJSClientBinding`. Ambiguous .js entries retain existing behavior. |
| K03 | Resolve literal lazy package imports with aliases and browser conditions. Chromium loaded package and relative imports. | `TestImportChunkUsesBrowserPackageEntry` |
| K04 | Preserve deep stylesheet order and restore minifier markers in one pass. An 80-level graph with 100,000 selectors passed. | `TestDeepStylesheetCascade`, `TestRestoreCSSMarkers`. Limits are 256 levels and 65,536 expansions. |
| K05 | Include loading templates in runtime feature selection. Both transition settings passed in Chromium. | `TestRuntimeUsagePreservesLoadingTemplate` |
| K06 | Limit renderer connections to 96 per host. Two 250-request waves had zero initial rejections, previously 50–74. | Queue time still consumes the request deadline. |
| K07 | Enumerate simple slug projections directly, skip proven unused bindings and batch small public copies. The 12-collection run improved from 154.47 to 31.26 seconds cold and 66.45 to 14.73 after editing, including verification. | `TestCollectionSlugParams`, `TestPageBindingSources`. Different workload from the comparison below. |
| K08 | Narrow invalidation for proven literal cross-collection lookups. One edit fell from 103 misses to 3 with 1,202 hits. Deliberate fanout still missed 104. | `TestPageContentCrossCollectionLookup`. Preserve conservative fallback for unknown dependencies. |
| K10 | Separate Brotli encoder state by size class and invalidate old cache tags. Seven paired builds matched byte for byte. | `TestPrecompressWorkerMixedSizeClasses` |
| K11 | Publish each public file by sibling temporary file and rename. A forced file-size failure left no truncated asset and retry succeeded. | `TestPublicCopyOrderAndContents` covers batch ordering and contents. Atomicity is per file. |
| K12 | Distinct page descriptions eliminated 100 Overload and six Extreme warnings. | External fixture change only. |
| F1 | Bound Node API request starts. A cold burst previously returned 51 HTTP 502s in 192 requests. Six repeats saw zero. | `TestAPITransportBurst`, `TestAPITransportNestedRequest` |
| K5 | Track direct image inputs and bypass disk caching for unresolved image wrappers. Truncated input now fails validation. | `TestImageCacheRejectsChangedMalformedSource`. Output cleanup remains open above. |

## Production comparison

Apple M5 Pro, 48 GiB, macOS arm64, Go 1.26.1 and Node 26. Field used 53
articles plus an index, 128 PNGs and 1,000 CSS rules. Times are milliseconds,
medians of five measured builds after warm-up. The large column uses one
collection, 5,000 articles, a sorted 5,000-link index, 25,000 PNGs, a
50,000-line largest article and 100,000 copied CSS rules.

| Generator | Field cold | Field edit | Field unchanged | Large cold, seconds |
| --- | ---: | ---: | ---: | ---: |
| Krate candidate | 187 | 157 | 148 | 65.296 |
| Hugo 0.172.3 | 68 | 51 | 52 | 9.273 |
| Astro 7.5.2 | 667 | 624 | 606 | 18.662 |
| SvelteKit 3.5.3 | 760 | 795 | 799 | 16.147 |
| Next.js 16.5.2 | 1,111 | 768 | 749 | 10.365 |

Large cold results use three runs for Krate (median) and one per peer.
Peer peak RSS ranged from 0.61 to 2.48 GiB. No framework timed out.
Repeat all peers before drawing broader conclusions. On Field, Krate dev
startup took 167 ms and edit-to-fresh-HTTP took 198 ms, compared with
15 ms for SvelteKit and 37 ms for Next.js on the edit check. Browser
paint, hydration, SSR throughput and interactive 3D performance require
separate comparisons.
