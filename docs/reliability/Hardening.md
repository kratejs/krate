# Krate JS standalone reliability

14 December 2026 · Local changes on top of `2e5549e` · macOS arm64

Krate JS passed the standalone correctness checks. The biggest remaining cost is **whole-collection page invalidation**. A single body edit on Strata Extreme changed one HTML page and its two compressed copies. All 304 page-cache lookups missed on that rebuild. Reusing rendered Markdown in dev reduces repeated parsing, but the page cache still depends on the full collection.

This historical snapshot covers the compiler, runtime, native shell and CLI controls. The [incremental report](Incremental.md) supersedes the cache and startup findings below.

## Verification

| Check | Passed | Skipped | Scope |
|---|---:|---:|---|
| Go compiler suite | 4,091 | 104 | All compiler packages, including subtests |
| JavaScript | 1,657 | 5 | Workspace tests, including the SSR sidecar |
| Native | 405 | 24 | Native module on macOS |
| Race detector | 2,477 | 103 | Build, bundler, plugin, MCP, JSX editing, IR and renderer |
| Chromium | 7 | 0 | Browser conformance, delayed dev subscription and trimmed runtime |
| WebKit | 5 | 0 | Production conformance, delayed dev subscription and trimmed runtime |

A further 42 watcher and server tests passed under the race detector after the public-file correction. The runs overlap. The race suite used normal Go instrumentation. Later edits also ran focused checks for the watcher, indirect inputs, Markdown, the diagnostic threshold and macOS signals. The native GUI run exercised all five shell tests under the race detector. Compiler and native vet, TypeScript, lint, formatting, version, documentation and compatibility checks passed. The build test package cross-compiled for Windows and Linux. Those binaries were not executed.

An intermediate full run exposed two failures in concurrent cache writing and damaged-index recovery. Holding a duplicate file descriptor reproduced a writer lock surviving its owner's close. The compiler now explicitly unlocks before closing. Four cache tests passed 50 shuffled repetitions each with the race detector, including the duplicate-descriptor case. These checks are separate from the earlier seven-package race run.

## Repaired behavior

| Failure | Change and evidence |
|---|---|
| Stale source between parse and cache write | The bundler records the hashes of the bytes it actually consumes, including cached imports. Conflicting reads prevent publication. Seven same-size, same-timestamp replacement cases failed before the change and passed afterward. |
| Stale indirect dependencies | Nested CSS composition, layout imports, CSS references and local Markdown images participate in cache validation. Missing files can become valid later. Six indirect-asset cases include replay into an empty output directory. Dynamic SSR image serving remains unverified. |
| Old cache files accumulate | Successful full builds remove retired page bodies only when the indexed name and digest match. A nonblocking writer lock protects publication and cleanup. Partial and failed builds keep unvisited pages. A 25-cycle test also preserved unrelated files and rejected stale writers. This does not establish a global disk quota or a memory bound for long sessions. |
| Collection rendering repeats | Dev rebuilds can reuse the last clean static Markdown render by input digest, renderer configuration and base path. MDX, image lookups and diagnostics take the ordinary rendering path. Frontmatter and schema validation always run. |
| A build finishes before a tab subscribes | The server sends a document revision in `Server-Timing` and the client resumes over SSE. Chromium caught up once after an intentional subscription delay. Slow listeners, disconnects, restart with an open stream and continuous writes have regression coverage. |
| A file event is lost | The watcher recovers after overflow and checks collection files in batches. Same-identity, same-size, same-time edits, creation, rename and removal were exercised. With 3,001 small files the fallback took 24 scheduled ticks and 89 ms of scan work per complete rotation. A tick checks up to 128 known paths and 2 MiB of file content. Large documents can span several ticks. |
| A plugin callback aborts the process | The plugin driver passes failure details as data and throws a catchable JavaScript error. The full plugin package passed three race repetitions and a separate run with VM pooling off. Other QuickJS integrations were outside this change. |
| Repeated controls hydrate with stale or missing handlers | The compiler orders setter-dependent initializers after their signal and preserves shadowed parameters. The repeated counter and event-factory behavior passed headless DOM tests. |
| Server-rendered imports stay stale | The Node sidecar versions module graphs across invalidations, shares pending imports, resolves symlinked project roots and reads manifest content instead of trusting timestamps. A malformed page list leaves the last usable manifest in place. |
| JSX edits silently drop imports or create name collisions | The structural editor supports bare stylesheet imports, reuses compatible imports and refuses conflicting bindings before writing. Tests include local shadows, type-only imports, comments, directives and CRLF. |
| Host updates disappear or arrive out of order | The app isolates subscriber failures and superseded writes. macOS tears down removed view subscriptions and flushes the final buffered signal after delivery. Sixty view replacements with 256 rapid updates each passed. The WebKit path was tested separately with a delayed main thread. |
| Task list checkboxes lack accessible names | The Markdown renderer emits escaped names from the task text. Nested tasks have their own name. The checker still flags genuinely unlabeled controls. |
| Duplicate titles and descriptions are printed but omitted from the count | The cross-page SEO rule now uses its declared warning severity. Tests cover defaults, explicit errors, disabled rules and failure thresholds. Sites using a warning threshold may now fail on real duplicates. |

## Standalone controls

Run `pnpm test:standalone <reference-cli> <candidate-cli> [new-report.json]` in the repository root. Supply both executable paths. The control creates temporary projects and refuses to overwrite an existing report.

The documentation-synced build passed three 12-stage runs, and the final CLI with the writer-lock correction passed the same 12 stages. They cover static output, collections, no-op builds, body edits, metadata, styles, binary copies, added and removed pages, quality checks, invalid content, recovery and a clean rebuild. Every stage checks the actual source hashes, exit status, diagnostics and output files, including generated declarations. The change journal is compared between builds with the same history. Clean output comparisons omit that history-dependent file. Only the known duplicate-title count and associated ordering correction is accepted. Deliberately corrupting a public binary or adding an unexpected validation diagnostic failed the control.

Treat the binary hashes as the build identifiers. Test binaries use `0.5.1` for compatibility with the existing reference. The evidence records SHA-256 digests. The checks are local and have not been installed as a required CI gate.

## Strata stress results

| Workload | Articles | Images | Files in output | Clean comparisons | Quality check |
|---|---:|---:|---:|---:|---|
| Smoke | 8 | 12 | 69 | 6 | 0 errors, 0 warnings |
| Field | 53 | 128 | 320 | 6 | 0 errors, 3 duplicate descriptions |
| Extreme | 300 | 3,000 | 3,933 | 3 | 0 errors, 6 duplicate descriptions |

All 15 clean comparisons passed. A second full cycle on the final CLI reproduced the same input and output hashes at every stage. Smoke and Field covered body, title, sort key, slug, schema and restoration. Extreme covered first build, unchanged rebuild, body edit, title edit, restoration, independent clean rebuilds and a final check. Its 10,000-line article and 10,000 CSS rules ran under the original 8,192 MiB guard. The first complete run with task labels peaked at 1,134 MiB. The last run peaked at 1,206 MiB for the process group. Sampling can miss brief spikes. The runs overlapped other local suites and are unsuitable as release performance budgets.

The Field comparison first checked a pre-label candidate against the original binary. It matched 317 of 320 files byte for byte. Sorting complete sitemap records accounted for the remaining three, with all 56 entries preserved and compressed copies verified. The final build then changed only the 53 article pages and their compressed copies relative to that candidate. All 188 added task names matched the adjacent visible text. In Extreme the same check verified 1,466 labels on 300 pages and decompressed all 600 affected compressed copies. The six remaining duplicate descriptions are in the generated fixture.

### Repeated saves

The watcher now compares public files in chunks and republishes only changes. Tests include same-size edits, permission changes, missing output, symlinks and a damaged final byte in a large file.

The independent Strata Field probe writes a unique revision every two seconds and reads back the article over HTTP. The first run saw 25 full builds for 15 saves. A delayed filesystem event test reproduced an extra rebuild. After deduplication, a repeat delivered all 15 revisions in 15 builds. Another run under load also delivered all 15 revisions, with 15 article builds plus three public-only notifications for identical PNGs.

The public-file fix passed a 15-save run with 15 builds and 15 reloads. On the final CLI, starting immediately after project generation produced one configuration restart and one extra build that started before the first save. The 15 article edits each had one full build. This startup behavior remains open.

The controlled repeat allowed three seconds after project generation before starting the server. It saw **15 of 15 saves** before the next scheduled write. It recorded 15 build events and 15 reloads. Median delay was 555 ms, the slowest response was 910 ms and the last revision arrived after 910 ms. Across 241 fresh requests there were 0 invalid responses and 0 regressions. The final revision stayed visible for three seconds. Peak sampled memory was 214 MiB. The test restored the edited source and verified process shutdown.

This measures HTTP availability. The delayed-subscription browser test is a separate check. The burst does not measure the time to a painted desktop frame.

## Remaining work

1. Prove narrower page dependencies for collections, layouts and list pages before skipping more rebuilds. Include search, feeds, slug, sort and schema changes in the proof. These Strata sites do not cover every plugin-generated index.
2. Measure retained memory across longer idle and close cycles. Repeat timings on a quiet machine before setting budgets.
3. Exercise Firefox, Linux and Windows native delivery, and an installed build. Browsers without navigation timing visibility still lack a first-document revision. The matching CLI and development runtime are both needed.
4. Keep the older issue register separate from these regression results. This pass does not certify every historical report, a published package, or downstream integration.

The [machine-readable results](Hardening-evidence.json) include the measurements and toolchain details.
