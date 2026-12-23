# Engine gaps, one page each

Found by comparing krate-doc with Chromium 156 on Krate's pages. Each page
is minimal; run both engines on it as the README one level up shows.
`crates/krate-doc/tests/repro.rs` loads the closed ones and checks the
rectangles Chromium gives (the has() page is checked in `tests/mutation.rs`).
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
| `font-size-fixed-point.html` | text is shaped at the 26.6 fixed point font size |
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
| `generated-content.html` | `::before` and `::after` with strings and `attr()` |

Open:

| Page | Chromium | krate-doc |
| --- | --- | --- |
| `generated-content.html` | `#e2s` starts at 57.8 after the counter `2. `; `#q` is 59.6 wide with its quotes | 48.9 for both: `counter()` and `open-quote` / `close-quote` produce nothing |
| `form-controls.html` | `details` is 24 px tall and its closed content has a box; `legend` is 57 px wide and sits on the fieldset border; a broken image shows its alt text (63 px) | `summary` is 25 px tall; the legend is full width inside the fieldset; no box for the alt text |
| `geometry.html` | `#br` and `#empty` have zero-width rectangles | no rectangle for a `br` or an empty inline box |
| `subgrid.html` | `#s1` is 100 px and `#s2` 200 px wide, on one row | both 300 px, on two rows: subgrid lays out as a plain grid |
