# Engine gaps, one page each

Found by comparing krate-doc with Chromium 156 on Krate's pages. Each page
is minimal; run both engines on it as the README one level up shows.
`crates/krate-doc/tests/it/repro.rs` loads the closed ones and checks the
rectangles Chromium gives (the has() page is checked in `tests/it/mutation.rs`).
The change that closed each is in `vendor/PATCHES.md`.

Closed:

| Page | What it shows |
| --- | --- |
| `inline-padding.html` | margin, border and padding of inline boxes: space on the first and last fragment, wrapping, white space after an edge, no break at an edge |
| `geometry.html` | `#rot` and `#moved`: rectangles include transforms |
| `table.html` | collapsed borders shared between cells, boxes for rows and row groups |
| `table-auto.html` | column widths of the auto table layout, cells spanning columns and rows, `border-spacing`, widths and percentages on cells, a border on a row |
| `table-caption.html` | `caption` above and below, a block directly in a `display: table` box |
| `line-height.html` | line heights are whole layout units (1/64 px) |
| `layout-units.html` | margins and paddings are whole layout units |
| `font-size-fixed-point.html` | 26.6 fixed point on Linux, hundredths of a pixel on macOS |
| `text-field-size.html` | intrinsic size of text fields and text areas, default button labels |
| `select-closed.html` | size of a closed select |
| `control-baselines.html` | baselines of checkboxes, radio buttons, range, progress, meter, select, text field, button |
| `checkbox-appearance.html` | a native checkbox or radio button drops author padding and border |
| `button-baseline.html` | baseline of a button without content |
| `form-controls.html` | the controls and HTML elements with their defaults (what is left open on it is listed below) |
| `has-invalidation.html` | `:has()` follows state, class, id and attribute changes, sibling combinators, insertions and removals |
| `container-query.html` | `@container` size queries, named containers, nested containers |
| `line-clamp.html` | `-webkit-line-clamp` |
| `ch-variable-font.html` | `ch` follows the weight of a variable font (put one next to it as `font.woff2`) |
| `overflow-scroll.html` | scroll containers: extent, clipping, scroll offsets, `position: sticky` inside |
| `sticky-viewport.html` | `position: sticky` in the viewport, at the top, at the bottom, inside a section |
| `fixed.html` | `position: fixed` at several scroll offsets: against the viewport, inside a transform, a filter, `contain: paint`, `will-change`, a scroll container, a sticky box; rectangles, `elementFromPoint`, paint |
| `fixed-sticky.html` | a sticky box inside a fixed panel never sticks |
| `inline-box-in-flex-item.html` | a flex item with an inline-flex box on its last line is as tall when measured as when laid out |
| `generated-content.html` | `::before` and `::after` with strings, `attr()`, counters and nested quotes |
| `chromium-paint.html` | hard stops, repeating stripes, blend isolation, double border, shadow colour and luminance mask. Checked with `--exact` in light and dark |
| `chromium-text.html` | fractional glyph origins, black on white and white on black, default smoothing and antialiased text on macOS |

The newer checks in `tests/it/{chromium,default,generated,paint}_css.rs` and `tests/it/text_paint.rs`
also cover mutations and fractional sizes. The macOS reference for these
cases was Chromium 161. The older fixed-font expectations above use Linux
fonts and may skip when those fonts are missing.

Open:

| Page | Chromium | krate-doc |
| --- | --- | --- |
| `form-controls.html` | a broken image shows its alt text (63 px) | no box for the alt text. The default summary height and legend placement now agree on macOS |
| `geometry.html` | `#br` and `#empty` have zero-width rectangles | no rectangle for a `br` or an empty inline box |
| `subgrid.html` | `#s1` is 100 px and `#s2` 200 px wide, on one row | both 300 px, on two rows: subgrid lays out as a plain grid |
