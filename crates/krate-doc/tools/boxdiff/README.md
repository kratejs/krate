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
- `report.mjs`: Markdown tables and `summary.json` from a run directory.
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

# the window: needs DISPLAY
node window.mjs --view $CARGO_TARGET_DIR/release/krate-view --doc $BIN --out win \
    --list pages.txt --fonts fonts.txt > window.md
```
