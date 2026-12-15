# Krate JS reliability and performance register

Updated 15 December 2026. The local P0 pass uses `e30d116` as its baseline.
Earlier results use the candidate based on `d39e93b`. See
[AGENTS.md](AGENTS.md) for local checks. Keep the original IDs
when updating a finding. The K01–K12 findings and the 80 coverage scenarios
use separate numbering. In particular, scenario K5 concerns images and
finding K05 concerns navigation.

## Local P2 optimisation · keyed tables and navigation

The first P2 pass uses the P1 closing runtime and the same compiler for both
builds. In Chromium, 50 updates to 5,000 unchanged keyed rows took 30.8 ms
before and 6.3 ms after. Fifty single-row edits took 27.45 and 7.0 ms.
These are synchronous runtime timings, excluding paint. Matching a live
sequence bypasses move planning. Reorders use one position map. Synthetic
duplicate keys can no longer collide with an explicit key containing a
null character. Keep the tests in `packages/runtime/src/list.test.ts` for
duplicate identity, hydration, late mismatches and value-mode replacement.

The 1,000-row production fixture preserved server-rendered nodes and passed
20 navigation round trips. At rounds 5, 10 and 20, Chromium reported 9,045
nodes and 33 listeners on both versions after releasing probe references.
The list runtime grew by 93 gzip bytes. The counter fixture stayed identical.
Keep the early navigation run out of retention claims because DevTools held
references. The sustained rebuild test under Deferred validation is separate.

Remaining evidence includes shared SSR comparisons, real mobile and GPU
measurements, energy, packaging and cross-platform validation.

## Local P1 pass and follow-up checks

The closing pass compares the saved local P1 build with the current tree.
Earlier P1 measurements compare against the local P0 binary. The deferred endurance IDs are separate
from these priority levels.

### 1. K09 · Readers stall during full development rebuilds

The closing pass reduced the time from the last of 24 alternating saves
to fresh HTTP from 3,904 to 2,134 ms on Strata II Overload. The longest
read took 11 ms and all four final readers saw the saved content. In a
separate open-tab comparison Chromium showed the last edit in 2,550 ms
(previously 4,436 ms). All 11,223 dev output file hashes matched.

The full watcher build shares dependency digests within one batch. Each
new batch checks inputs again. Dev can reuse verified public assets and
one large stylesheet after resolving imports, directives and URLs. Keep
`TestDevFullBatchRefreshesInputs` and `TestPageCSSDevMemoInvalidation`.
The server can return recent static documents to eligible anonymous probes
with `X-Krate-Dev-Snapshot: previous` and `no-store`. Browser navigations,
personalized requests and dynamic pages still wait. Measure time to the
final revision separately from the duration of one read.

Chromium preserved independent counters on two routes through eight edits
to a shared import, including two labels and inline emphasis. Median time
for both tabs fell from 232 to 96 ms. The original
eight button edits still preserved state. Atomic saves kept focus. When
one tab had unexpected live text only that tab reloaded. Handler changes
reloaded and the new behavior worked. Both tabs recovered from a syntax
error. Keep `TestDevLabelPatch`, `TestDevBuildSnapshot` and
`text-patch.test.ts`. The fast path is limited to eight routes, 32 changes
per document and supported static leaves. Reload other changes to avoid
retaining stale code or applying a partial update.

### Embedded API scheduling

Queued requests can expire or cancel before acquiring a VM. Keep the shared
worker by default. Reserve `ssr.apiRouteWorkers` only for routes that can
run with independent module state. Five unique streams took 516 ms on P0,
517 ms by default and 108 ms with five dedicated stream workers. All
40,464 measured HTTP probes passed. Repeat concurrent streams and an unrelated
echo request when changing worker allocation or deadlines.

### 2. K07 · Collection scaling and repeated build work

The [parameter path](packages/compiler/internal/build/generatestaticparams.go)
now removes an unreferenced, direct slug enumerator before per-page content
inlining. The template still enumerates all routes. Keep the fallback for
observable references, unknown content scope and other projections.
`TestPruneSlugEnumerator` exercises the boundary.

Strata II measured three repeats on the same Mac as the comparison below.
The original Capacity fixture (5,001 pages and 25,000 images) fell from
65.30 to 19.07 seconds cold and from 13.95 to 1.95 GiB sampled peak RSS.
The checker verified routes, article content, order, and asset hashes.
The 1,001-page cold build fell from 4.03 to 3.56 seconds. The 54-page
cold median across five measured trials fell from 187 to 180 ms.

With 2,000 tiny articles in one collection, median cold peak RSS dropped
from 3,116 to 153 MiB and elapsed time from 1.820 to 1.412 seconds.
An unchanged build took 630 ms (previously 912), with 2,001 hits and one
miss. Its aggregate CPU time fell from 3.99 to 3.46 seconds, although
retired instructions increased from 20.70 to 21.48 billion. The output
walk reads sibling directories concurrently, then visits files in sorted
order. Chunk validation uses the actual list of published public files.
See `TestWalkOutputFiles` and `TestCheckChunkRefsFailsBuild`.

For K11, six alternating pairs with 4,096 binary assets reduced median
unchanged time from 392 to 327 ms and edit time from 395 to 328 ms.
Each run verified all 8 MiB. Directory traversal now avoids redundant
metadata lookups. Eligible leaf directories with at least 32 small files
can move as a unit after checks for membership, ownership, permissions,
identity, links and byte equality. Keep `TestPublicCopyWholeDirectory`
and the restored-timestamp, corruption and deletion controls. Windows
continues to use ordinary atomic copies.

The closing pass measured 16.766 seconds on Capacity, 3.072 seconds on
Overload and 164/121/112 ms on Field cold/edit/unchanged. Field cold took
160 ms in P1 and 180 ms in P0. Ten alternating pairs on Field showed
175.2 ms before and 176.7 ms after. The 125-article cold repeat moved from
128.8 to 129.2 ms. Both cases matched all checked digests.

The 50,000-line cold case rose from 501 to 527 ms in the original
three-run comparison. Ten alternating pairs on fresh inputs did not
reproduce that increase (535 ms baseline, 525 ms candidate). Keep this
case in the suite. Warm RSS increased by up to 5.4% on smaller fixtures.

Plain static exports now delay eligible HTML until final asset names are
known and run one compression pass. Hooks, checks and dynamic paths retain
the earlier publication order. Keep source and staged file byte checks.
For 2,000 articles, cold, edit and unchanged medians were 1.364, 0.542 and
0.569 seconds. The 4,096 binary file case stayed near 396 ms. Five warm
pairs with 512 compressible text assets went from 300 to 270 ms. Production
cold medians fell from 180 to 160 ms on Field, 3.56 to 3.25 seconds on
Overload and 19.07 to 17.26 seconds on Capacity. All 71,025 article
digests matched across the scaling runs, including warm-up. Check
the output tree after changes to plugins, public files and shared layouts.
Keep clean-build parity and compare CPU time as well as elapsed time when
changing worker limits. The original comparison below remains historical.

### 3. K5 · Obsolete image variants reach the output

Warm graphics output matched all 995 expected files with zero old variants
(previously three). Only active variants and metadata are published.
Layouts and cached pages contribute their image dependencies. Cache schema
15 rebuilds old page records once. Unused private variants remain reusable.

### 4. M2 · Recovery after interrupted publication

The next writer holding the page lock removes recognized temporary page,
index and CSS files. The stage lock protects active output trees. Only
versioned `previous-v2-` stages are reclaimed. Older unmarked stages are
left alone because older writers do not participate in locking. Four kills
around body and index rename recovered with zero abandoned temp files,
previously two. Keep
`TestRecoverInterruptedPageWrites` and the kill-and-restart probes.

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
