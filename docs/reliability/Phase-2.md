# Krate JS · Phase 2

14 December 2026 · Local working copy based on `2e5549e`

The compiler now lets a caller plan JSX edits before changing a project. The separate macOS layout fix prevents previous split sizes from surviving a layout change. Both changes have standalone controls.

## Which behavior changed

| Area | New behavior | Compatibility |
|---|---|---|
| JSX editor | An explicit `includeSources` option on a `jsx_edit` dry run returns proposed UTF-8 text keyed by project-relative path. The normal guards run first. An unrepresentable or redacted plan fails before publication. | The ordinary dry run retains its existing shape. Applying an edit does not opt into returning source text. |
| macOS native views | The temporary layout container owns the fixed-size constraints. Rebuilding it releases those constraints even when the same views survive. | The native package and the site compiler are separate dependencies. Updating a CLI does not update the native dependency. |

The source preview lets a caller back up all affected files before applying edits. Krate can also apply edits directly.

## Independent verification

- The full compiler rerun passed **4,034 tests and subtests** with 103 skips. The first run failed once while the development server tried to bind a local port already in use. The affected test passed six focused repetitions and the full rerun. That result leaves the original timing issue under observation.
- The [standalone control](../../scripts/standalone-control.mjs) passed all **11 stages** against an unchanged reference. They include a static site, a collection, warm builds, four kinds of edits, checks, intentional validation failure, recovery and a clean rebuild.
- The Strata Field comparison examined **320 artifacts**. Of those, 317 matched byte for byte. The sitemap and its gzip and Brotli versions differed. The comparison verified all 56 entries after accounting for ordering. The output hashes and timings remain in the [measurements](Phase-2-evidence.json).
- The macOS test found 45 lingering constraints across 15 layout changes before the fix. Its repeated runs passed after the fix, including with the Go race detector. The native Darwin package also passed. This result applies to the candidate source.
- Five JSX cases ran against each of the installed CLI, the reference and the changed CLI. All 15 reconstructed outputs matched direct application, including line-ending and final-newline cases. Older CLIs required reconstruction from the diff.

## Later checks

The [standalone hardening report](Hardening.md) covers hydration, plugins, cache publication and reloads. The [incremental results](Incremental.md) supersede the original Extreme measurements. See the [remaining checks](Krate-backlog.md) for the open work.
