# boxdiff

Measures how close `krate-doc` (crates/krate-doc) is to Chromium on the pages
Krate emits. Needs Playwright with its Chromium (`pnpm exec playwright install
chromium`).

- `capture.mjs`: the reference. Serves a dist directory on a loopback port,
  opens a page in headless Chromium with JavaScript disabled, device scale
  factor 1 and unhinted subpixel text, and writes the same JSON as
  `krate-doc layout` plus a full-page PNG. With `--scroll X,Y` (both
  tools) the viewport is scrolled there first: rectangles stay page
  coordinates, so a box fixed to the viewport is expected further down the
  page, and the PNG shows the viewport.
- `fontprobe.mjs`: asks Chromium which installed font each generic family and
  each family named in the CSS resolves to, and writes the font map
  `krate-doc --fonts` reads, so both engines use the same font files.
- `compare.mjs`: pairs the elements of two reports and counts matches:
  absolute rectangle, position in the parent, size, and both of the last two
  together (the measure that leaves out offsets inherited from an ancestor).
  It also names the first element where a mismatch starts. The header
  comment states what is excluded.
- `run.mjs`: both engines and the comparison over a list of pages. `--reuse
  <run dir>` takes the Chromium side from an earlier run of the same pages.
- `report.mjs`: Markdown tables and `summary.json` from a run directory, with
  optional visual regression threshold evaluation (`--preset`, `--thresholds`,
  `--baseline`, `--enforce`).
- `thresholds.mjs`: evaluates Chromium visual regression thresholds (pixel
  fidelity, layout box fidelity, element tree parity, capture integrity and
  optional baseline-relative regression limits) on any run directory.
- `window.mjs`: the window instead of the document: for each page a
  Chromium screenshot of the viewport, captures of the `krate-view` window
  with both painters and the document's own raster, and the share of pixels
  that differ. Needs an X display.
- `repro/`: minimal pages for the engine gaps found this way, closed and open.

```sh
BIN=$CARGO_TARGET_DIR/release/krate-doc
node fontprobe.mjs --out fonts.txt dist
node capture.mjs --root dist --page index.html --viewport 1280x800 --out c.json --png c.png
$BIN layout --root dist --page index.html --viewport 1280x800 --fonts fonts.txt --out k.json --png k.png
node compare.mjs c.json k.json
$BIN pixdiff c.png k.png --side side.png

# many pages: one line per page, "<set> <dist dir> <page> <viewport> [<scroll>]",
# the scroll offset as X,Y
node run.mjs --bin $BIN --out out --fonts fonts.txt --list pages.txt --png
node report.mjs out > report.md

# Repeat at two device pixels per CSS pixel, keeping the same CSS viewport.
# Both scaled viewport dimensions must be whole numbers of device pixels.
node run.mjs --bin $BIN --out out-2x --fonts fonts.txt --list pages.txt --png --scale 2
node report.mjs out-2x > report-2x.md

# the window: needs DISPLAY
node window.mjs --view $CARGO_TARGET_DIR/release/krate-view --doc $BIN --out win \
    --list pages.txt --fonts fonts.txt > window.md
```

## Strict paint check

On the reference Mac, run the complete check from the repository root.
Use a fresh directory for each run so a failure leaves both images intact.

```sh
cargo build --locked -p krate-doc
out="$(mktemp -d)/strict"
node crates/krate-doc/tools/boxdiff/strict.mjs \
  --bin "${CARGO_TARGET_DIR:-target}/debug/krate-doc" --out "$out"
```

After six exact captures this runs the light paint fixture once more,
changing the top left pixel from white to `#feffff` on the native side
only. Expect one failed comparison in the log. The check succeeds only if
the gate rejects that single pixel at tolerance zero and the same pair
passes at tolerance one. Inspect `summary.json` and the PNGs under
`control/paint/chromium-paint.html@448x176/` in the output directory.

### Running individual lists

From the repository root, compare the six hard-edged samples with a fresh
Chromium screenshot in both colour schemes. On macOS the second list
also tests fractional positions, saturated colours, translucency and both
smoothing modes on twelve lines of Arial, Times and Courier. Different system fonts, font smoothing
settings or Chromium releases can change this reference.

```sh
cargo build --locked -p krate-doc
out="$(mktemp -d)"
for scheme in light dark; do
  node crates/krate-doc/tools/boxdiff/run.mjs \
    --bin "${CARGO_TARGET_DIR:-target}/debug/krate-doc" --out "$out" \
    --list crates/krate-doc/tools/boxdiff/paint.txt --scheme "$scheme" --exact || exit 1
  if [ "$(uname -s)" = Darwin ]; then
    node crates/krate-doc/tools/boxdiff/run.mjs \
      --bin "${CARGO_TARGET_DIR:-target}/debug/krate-doc" --out "$out" \
      --list crates/krate-doc/tools/boxdiff/text-macos.txt --scheme "$scheme" --exact || exit 1
  fi
done
```

`--exact` captures both sides again and fails on a single unequal RGB
pixel, a different image size, an incomplete capture, a failed resource
request or an empty selection. It implies `--png --force` and rejects
`--reuse`. See `exact.reasons` in each successful capture's `result.json`.
Use self-contained pages. Chromium can block script preloads when scripts
are disabled. The capture records a CSP-blocked script separately in
`blocked_script_preloads` only if the page declares it as a preload and
the same-origin file exists under the served root. Missing files, HTTP
errors and other failed requests still fail resource checks. Thresholds
read older browser evidence from the adjacent `c.json`. Recapture pages
that lack this evidence. Run the box comparison to find offscreen shifts.

For exploratory comparisons, `--png` counts pixels where any RGB channel
differs by more than 16 (adjustable via `--tolerance N`). `--scheme light` is
the default. Dark output adds `+dark` to the directory name so the two runs
can share an output root. Reuse references only with the same page bytes,
viewport, scroll, device scale, fonts and browser settings. With JavaScript
disabled this measures the static page before hydration.

## Visual regression thresholds

Beyond `--exact` (zero differing pixels on tiny controlled fixtures), real
pages need multi-dimensional regression thresholds that catch visual, layout
and structural breaks without breaking on benign font antialiasing differences.

`thresholds.mjs` (also integrated into `run.mjs` and `report.mjs`) enforces
five categories together:

1. **Capture integrity:** rejects `krate-doc`/Chromium errors, missing or
   truncated PNGs, mismatched image dimensions, pixdiff tolerance mismatches
   and missing or blocked resources.
2. **Element tree parity:** requires `tree.same === true` (or aggregate
   `maxTreeMismatches`).
3. **Layout box fidelity:** checks `abs[1]`, `local[1]` and `size[1]` 1 CSS px
   match shares plus `render_differs` (elements rendered by one engine only).
4. **Pixel fidelity:** checks `share`, `share_common_area` and optional
   `differing` pixel counts at the configured channel `--tolerance`.
5. **Baseline regression detection (`--baseline <dir>`):** compares each page
   against an earlier run directory and fails if pixel diff share or differing
   pixel count grows past allowed slack, if 1 CSS px layout match drops, if a
   previously matching element tree breaks, or if a baseline page is missing.

Built-in presets:

| Preset | Tolerance | Per-page pixel limit | Aggregate pixel limit | Layout 1px floor | Baseline slack |
| --- | ---: | ---: | ---: | --- | --- |
| `exact` | 0 | 0% (0 px) | 0% (0 px) | tree same, 0 one-engine | 0 px, 0% boxes |
| `strict-component` | 16 | <= 1.0% | <= 0.5% | >= 98% page / >= 99% agg | +0.1% / +25 px, 0% boxes |
| `site` | 16 | <= 5.0% | <= 0.5% | >= 95% local / >= 99% agg | +0.1% / +50 px, 0% boxes |

```sh
# Gate a run directly during capture:
node crates/krate-doc/tools/boxdiff/run.mjs \
  --bin $BIN --out out --fonts fonts.txt --list pages.txt \
  --preset site --baseline prev-out

# Evaluate an existing run directory (exit 1 on failure):
node crates/krate-doc/tools/boxdiff/thresholds.mjs out \
  --preset strict-component --baseline prev-out --out out/thresholds.json

# Include the threshold table in report.mjs and fail on violations:
node crates/krate-doc/tools/boxdiff/report.mjs out \
  --preset site --baseline prev-out --enforce > report.md

# Custom JSON config (supports "extends" and per-page "pages" overrides):
node crates/krate-doc/tools/boxdiff/thresholds.mjs out --thresholds my-thresholds.json
```

Run the threshold unit tests without Chromium or `krate-doc`:

```sh
node --test crates/krate-doc/tools/boxdiff/thresholds.test.mjs
```
