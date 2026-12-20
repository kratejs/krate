# Krate JS reliability and performance register

Updated 17 December 2026. The local P0 pass uses `e30d116` as its baseline.
Earlier results use the candidate based on `d39e93b`. See
[AGENTS.md](AGENTS.md) for local checks. Keep the original IDs
when updating a finding. The K01–K12 findings and the 80 coverage scenarios
use separate numbering. In particular, scenario K5 concerns images and
finding K05 concerns navigation.

## Rust hydration · 17 December 2026

Chromium adopted 37 of 37 built examples, up from 21. The benchmark
counter and list passed the same mutation check. The React differential
matched 192 of 198 fixtures. All 186 fixtures with server markup retained
their elements during synchronous adoption. The two optimistic fixtures
that access window during render run only the interaction comparison.
The duplicate-key negative test intentionally emits a diagnostic.

The probes compare element identity and typed input values both during
adoption and 100 ms later. The deferred filter removes three specific rows
after its query changes. The test checks those rows and rejects any other
replacement. The time limit leaves slower asynchronous work unmeasured.

A class boundary now retries the children in the browser. The demo throws
again and keeps the fallback and its neighbouring button. A browser-only
child that succeeds replaces the fallback. The server hides the original
exception even when the fallback renders the message. Hook IDs use the
project-relative file path and skip sites reachable from unresolved
regions. Real React islands still mount their own contents in a retained
host.

The runtime checks passed in Chromium with the Go compiler. Its separate
React comparison matched 173 of 181 fixtures with eight P2 differences
and no P0 or P1 differences.

## Rust serving and standalone builds · 20 December 2026

The W5 Next Starter root and SaaS dashboard each returned 307 with one
Location on both binaries, pointing to /en and /sign-in respectively.
Rust now skips the sidecar's second copy of the redirect target while
forwarding both cookies in the middleware regression.

On Tailwind Blog, Go (W4 fixture) and debug Rust (W5 fixture) served
identical homepage CSP values and Chromium logged the same rejection of
https://cloud.umami.is/script.js. The two krate.config.ts files match.
Their script-src allows analytics.umami.is and omits cloud.umami.is.
The framework leaves the application's policy intact.

On invalid collections the standalone Rust build retires a fully managed
output under the publication lock. Live builds, symlink targets and
directories with unlisted files retain the previous site. The pipeline
test checks retention, cleanup, generated types and recovery.
Go and Rust each passed 12/12 strict stages against themselves. The
Go-to-Rust semantic control passed 12/12. Strict cross-compiler comparison
passed all candidate clean checks, then failed on the first static stage.
The HTML, CSS path, manifest, publication marker, change report and
krate-env.d.ts differ. The CSS bytes match.

## Rust warm builds and publication · 17 December 2026

The pipeline tests build twice with one cache, assert the hit count and
inspect the output. They cover inserted routes, CSS fonts, runtime imports
of async islands, transitive tier changes, edited icons and newly available
Markdown images. The tier test also compares a clean build. A fresh copy of
the docs project rendered the count of five sites on the comparison page.

Publication keeps the original unlisted files reachable through a failed
swap. The regression injects a failure and checks their contents. Encoded
assets are verified on reuse, so an in-place edit to a hard link causes
recompression on the next build. An edit can still affect other readers
of the same inode before that build. The cache retires abandoned objects
by generation under the project lock.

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

Strata II production medians on the closing P1 pass were 16.766 seconds
for 5,001 pages and 25,000 images, 3.072 seconds for Overload and
164/121/112 ms on Field cold/edit/unchanged. Keep the clean-build digest
checks when changing collection expansion or asset publication.

For K11, six alternating pairs with 4,096 binary assets reduced median
unchanged time from 392 to 327 ms and edit time from 395 to 328 ms.
Each run verified all 8 MiB. Keep `TestPublicCopyWholeDirectory`,
`TestStagePreviousOutput` and the restored-timestamp, corruption and
deletion controls. Windows continues to use ordinary atomic copies.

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

The original investigation recorded 12 findings. See K09 and K07 above
for the follow-up measurements. The separate coverage register reached
75 of 80 bounded passes. P1–P5 remain deferred. The large run passed 49 groups.
The standalone and collection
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
| K07 | Enumerate simple slug projections directly, skip proven unused bindings and batch small public copies. The 12-collection run improved from 154.47 to 31.26 seconds cold and 66.45 to 14.73 after editing, including verification. | `TestCollectionSlugParams`, `TestPageBindingSources`. This run includes verification time. |
| K08 | Narrow invalidation for proven literal cross-collection lookups. One edit fell from 103 misses to 3 with 1,202 hits. Deliberate fanout still missed 104. | `TestPageContentCrossCollectionLookup`. Preserve conservative fallback for unknown dependencies. |
| K10 | Separate Brotli encoder state by size class and invalidate old cache tags. Seven paired builds matched byte for byte. | `TestPrecompressWorkerMixedSizeClasses` |
| K11 | Publish each public file by sibling temporary file and rename. A forced file-size failure left no truncated asset and retry succeeded. | `TestPublicCopyOrderAndContents` covers batch ordering and contents. Atomicity is per file. |
| K12 | Distinct page descriptions eliminated 100 Overload and six Extreme warnings. | External fixture change only. |
| F1 | Bound Node API request starts. A cold burst previously returned 51 HTTP 502s in 192 requests. Six repeats saw zero. | `TestAPITransportBurst`, `TestAPITransportNestedRequest` |
| K5 | Track direct image inputs and bypass disk caching for unresolved image wrappers. Truncated input now fails validation. | `TestImageCacheRejectsChangedMalformedSource`. Output cleanup remains open above. |
