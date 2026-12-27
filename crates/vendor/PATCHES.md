# Vendored engine crates

Copies of crates the native document engine (`../krate-doc`) needs to
change, wired in through `[patch.crates-io]` in the manifest of the workspace.

| Crate | Version | Upstream | Commit |
| --- | --- | --- | --- |
| `blitz-dom` | 0.3.0-beta.6 | https://github.com/DioxusLabs/blitz `packages/blitz-dom` | 1c447cb07a60249eeed942f080e6985224ed61ac |
| `blitz-paint` | 0.3.0-beta.6 | https://github.com/DioxusLabs/blitz `packages/blitz-paint` | 1c447cb07a60249eeed942f080e6985224ed61ac |
| `stylo_taffy` | 0.3.0-beta.6 | https://github.com/DioxusLabs/blitz `packages/stylo_taffy` | 1c447cb07a60249eeed942f080e6985224ed61ac |
| `winit` | 0.30.13 | https://github.com/rust-windowing/winit | e9809ef54b18499bb4f2cac945719ecc2a61061b |
| `accesskit_atspi_common` | 0.21.2 | https://github.com/AccessKit/accesskit `adapters/atspi-common` | 6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8 |
| `stylo` | 0.24.0 | https://github.com/servo/stylo `style` | 32359dc3f17780ee269980cb7a3a7f8597a1dc0e |
| `parley` | 0.13.0 | https://github.com/linebender/parley `parley` | 32a137efbb228ad0b1c6a46b979dfb55d4584eae |
| `parley_engine` | 0.13.0 | https://github.com/linebender/parley `parley_engine` | 32a137efbb228ad0b1c6a46b979dfb55d4584eae |

The Blitz crates are `MIT OR Apache-2.0` (`stylo_taffy` also offers MPL-2.0; it is used
here under MIT OR Apache-2.0). `LICENSE-MIT` and `LICENSE-APACHE` are taken from the
upstream repository at that commit; the published crates carry no licence
file). `stylo` is MPL-2.0 (`stylo/LICENSE`, from its repository at that
commit): changes to its files have to stay published with them. It is
vendored in part because `@container` and the container query units are
compiled out of its Servo configuration (`cfg!(feature = "gecko")`), which
no setting can change from outside. The first commit of each crate directory is the published crate contents
unchanged (`src/`, `assets/`, `Cargo.toml`, `Cargo.toml.orig`,
`.cargo_vcs_info.json`), so `git log -p -- crates/vendor` is the diff
against upstream.

## Changes

Each change is marked `Krate patch` in the source. "Repro" is the page under
`../krate-doc/tools/boxdiff/repro/` and the test in `../krate-doc/tests/it/repro.rs` that
cover it.

### 1. Transformed bounding rectangles

- What: `BaseDocument::get_transformed_bounding_rect` (`blitz-dom`
  `document.rs`, about 50 lines): the border box with the 2D transforms of
  the element and its ancestors applied, as `getBoundingClientRect` reports.
- Why: `get_client_bounding_rect` ignores transforms, so a rotated icon or an
  off-canvas panel was reported where it is laid out, not where it is drawn.
- Repro: `geometry.html`, test `geometry_with_transforms`.
- Upstreamable: yes, as a fix to `get_client_bounding_rect` itself.

### 2. Margin, border and padding of inline boxes

- What: `blitz-dom` `layout/inline/strut.rs` (new, about 200 lines),
  `layout/inline/build.rs`, `layout/inline/layout.rs`,
  `layout/text_transform.rs` (one field), `node/node.rs`
  (`Node::inline_box_sides`, strut handling in `inline_fragment_boxes`);
  `blitz-paint` `text.rs` (`draw_inline_backgrounds` rewritten, about 250
  lines), `render.rs` (one argument).
- Why: a non-atomic inline box (`<code>`, `<a>`, a badge `<span>`) reserved no
  space for its inline-axis margin, border and padding and drew no border.
  This was the largest measured gap (92 percent of size mismatch origins).
- How: each side that reserves space is a zero-height in-flow Parley inline
  box (a strut) at the box's start or end, so the space stays with the first
  or last fragment when the box wraps and the line height is unchanged.
  Parley makes both sides of an inline box a break opportunity, which a box
  edge is not, so a strut is joined to its text with U+2060 and a line-break
  override suppresses the break at a joiner. Whether the line may break
  outside the edge follows the characters around it. White space after an
  edge collapses with white space before it. Fragment rectangles and
  painting take the struts into account and leave out white space hanging at
  a line end. Backgrounds and borders are painted once per box per line, with
  the content area of the box's font plus vertical padding and border, and
  with the start and end edges only on the fragment that has them.
- Also: the same override applies Parley's `CHROMIUM_LINE_BREAK_OVERRIDE`
  (Chromium's break preferences for ASCII punctuation), which Blitz leaves
  off.
- Fragment rectangles (`inline_fragment_boxes`) report the content area of
  the box's font (ascent and descent rounded to whole pixels as Blink does)
  plus vertical padding and border, where upstream reported the line box.
- Limits: in right-to-left text the margin part of a strut is taken off the
  wrong side of the reported rectangle; a strut is a U+FFFC in the text that
  editing and selection code sees as an atomic inline; break rules at an
  edge are approximated for ASCII pairs (space, hyphen, question mark) and
  taken from ICU otherwise.
- Repro: `inline-padding.html`, test `inline_padding`.
- Upstreamable: the behaviour yes, the mechanism probably not as is. Upstream
  would want Parley to expose break control on inline boxes
  (`parley_engine::InlineObject::break_before` and `break_after` exist but
  `parley::InlineBox` does not pass them through), which removes the joiner.

### 3. Used border and padding overrides (`stylo_taffy`)

- What: `UsedBoxOverride` on `TaffyStyloStyle` (`stylo_taffy` `wrapper.rs`,
  about 25 lines), carried on `ElementData::used_box` and applied in
  `Node::layout_style` (`blitz-dom`).
- Why: some boxes lay out with used values that are not their computed
  values: a cell of a table with collapsed borders, a native checkbox. The
  wrapper read border and padding straight from the computed style.
- Upstreamable: yes in principle; upstream may prefer per-case handling.

### 4. Tables

- What: `blitz-dom` `layout/table.rs` (about 450 lines added), the call site
  in `layout/mod.rs`; `blitz-paint` `render/border.rs`
  (`draw_collapsed_cell_borders`), `render.rs`.
- Column widths: `TableContext::auto_layout_style` computes the column
  widths of the auto table layout (minimum and maximum content widths per
  column, cells that span columns, widths and percentages on cells, the
  successive guesses of css-tables-3, free space in proportion to the
  maximum content widths) and gives them to the grid as fixed tracks.
  Upstream left `auto` tracks to the grid algorithm, which shares space
  equally where a table shares it in proportion.
- Collapsed borders: `collapse_borders` resolves the border at each cell
  edge (widest of the cell's, its neighbour's, the row's and the table's);
  a cell's used border is half of it, the table's border half of the outer
  ones, and there is no gutter. Upstream used the first cell's border for
  every gutter and for the table border, so a table whose cells only have a
  bottom border came out a border too tall per row and too wide.
- Painting: each cell paints the collapsed borders around it at full width in
  the winner's colour, snapped to device pixels, after its background.
  Upstream painted one uniform grid under the cells.
- Rows and row groups: `set_row_boxes` gives them the box that covers their
  cells, so `getBoundingClientRect` on a `tr`, `thead` or `tbody` works.
- Fix: `ColumnCursor::place` freed the columns of a cell spanning two rows
  one row early, so `TableCell::column` was wrong for the cells after it.
- Limits: borders of row groups, columns and column groups do not take part
  in collapsing, nor does the precedence of border styles; a translucent
  collapsed border is painted twice where two cells share it; `min-width`
  and `max-width` on cells are not used for the column widths.
- Captions: a `caption` is a grid item in a row of its own above or below
  the table's rows (`caption-side`), across all columns, with margins that
  take it out to the table's border edge, so the table's box covers the
  caption as in browsers. Upstream dropped captions. Limits: the table's own
  border and background are painted around the caption too; a caption does
  not widen the table.
- Anonymous cells: a box inside a table that is not a table part is laid
  out as a cell in a row of its own (`display: table` on a plain wrapper).
  Upstream dropped it. Limit: consecutive such boxes each get a row, and
  inline content directly in a table is still not handled.
- Repro: `table.html`, `table-auto.html`, `table-caption.html`, tests
  `table_collapsed_borders`, `table_auto_layout`,
  `table_captions_and_anonymous_cells`.
- Upstreamable: the cursor fix and row boxes yes; column widths and border
  collapsing are the behaviour upstream wants but it may choose to write a
  table algorithm instead of feeding a grid.

### 5. Line heights in layout units

- What: `blitz-dom` `stylo_to_parley.rs` (about 15 lines): the used line
  height is rounded to 1/64 px the way Blink does it (font size rounded to a
  unit, times the number, rounded down; a length rounded to the nearest).
- Why: unrounded, each line differs from a browser's by up to 0.015 px; the
  largest docs pages have 3,000 lines and ended 3.5 px off, which put every
  element after the first few hundred lines outside the 1 px tolerance.
- Repro: `line-height.html`, test `line_height_in_layout_units`.
- Upstreamable: yes if upstream wants Blink's numbers; Gecko uses 1/60 px.

### 6. Font size in 26.6 fixed point

- What: `blitz-dom` `stylo_to_parley.rs` (5 lines): the font size given to
  Parley is rounded down to 1/64 px.
- Why: Chromium on Linux shapes through FreeType, whose character size is
  26.6 fixed point, so 11.7px text is shaped at 11.6875px and 14.4px text at
  14.390625px. Text was 0.1 percent wider here than in the reference. That is
  far below the tolerance for a box, but it decides whether content that
  fills its line exactly (a table cell at its column's width, a shrink-to-fit
  box) wraps, and one extra line moves everything below it: this took the
  elements within 1px of their absolute position from 79 to 92 percent.
- Chromium behaviour that is a platform detail (not CSS): counted
  separately in the results. See change 75 for macOS.
- Repro: `font-size-fixed-point.html`, test `font_size_in_fixed_point`.
- Upstreamable: no; it belongs behind a switch for comparing with Chromium
  on Linux.

### 7. Form controls

- What: `blitz-dom` `font_metrics.rs` (`control_font_metrics`, about 110
  lines), `layout/mod.rs` (text field, text area, select, checkbox and radio
  branches), `layout/construct.rs` (the label of a select), `node/node.rs`
  (`select_options`, native checkbox box), `mutator.rs` (default labels);
  `blitz-paint` `render/form_controls.rs` (select arrow), `render.rs`.
- Text fields: Blink's intrinsic size. The width is `size` (20) times the
  font's average character width plus the width of its bounding box less
  one average character, the height one normal line of the font, or the
  line height when that is larger. The width no longer shrinks to the space
  available. The baseline is that of the text. Upstream: 300px shrunk to the
  available space, 1.2em tall, no baseline. `type=number` is sized the same.
- Text areas: `cols` (20) average characters plus 15px for a scrollbar,
  `rows` lines. Upstream: 300px or 0.6em a column.
- Select, closed: as wide as its widest option plus 20px for the label inset
  and the arrow, one line plus 2px tall, with a native appearance; the bare
  label with `appearance: none`. The selected option's label and an arrow
  are drawn. Upstream gave a select no size and drew nothing.
- Checkboxes and radio buttons: with a native appearance they take no author
  padding or border; their baseline is the bottom of the border box; radio
  buttons are sized like checkboxes.
- Submit and reset inputs without a `value` get the default label. A button
  without content has its baseline at the bottom of its content box
  (`layout/inline/layout.rs`); `ua.css` makes buttons border boxes.
- `krate-doc`'s `ua.css` gives `progress`, `meter` and range inputs the
  sizes of Chromium's sheet, so they get a box; `blitz-paint` draws a plain
  track and value for each (`draw_bar`, `draw_range`), not the platform look.
- Limits: a list box (`multiple` or `size`) is sized like a closed select;
  option widths are measured without shaping; date, time, color and file
  inputs are not sized. Interaction with a select is patch 23.
- Repro: `text-field-size.html`, `select-closed.html`,
  `control-baselines.html`, `checkbox-appearance.html`,
  `button-baseline.html`, `form-controls.html`.
- Upstreamable: yes, piece by piece; the constants are Blink's.

### 8. `ch` and the selected font instance

- What: `blitz-dom` `font_metrics.rs` (10 lines): the advance of `0` is
  measured on the instance fontique selected for the weight, as the shaper
  does, not on the font's default instance.
- Repro: `ch-variable-font.html` (needs a variable font next to it); test
  `ch_unit_follows_the_font_weight` uses the docs theme's Inter.
- Upstreamable: yes.

### 9. `:has()` invalidation

- What: `blitz-dom` `stylo/traversal.rs` (`invalidate_relative_selectors`,
  about 130 lines), `mutator.rs`
  (`invalidate_relative_selectors_for_mutation`, about 90 lines),
  `document.rs` (`style_depends_on_state`), `stylo/dom.rs`
  (`each_custom_state` no longer panics).
- Why: Stylo keeps the dependencies of relative selectors apart from the
  ones its style traversal checks against a snapshot, and expects the
  embedder to run `RelativeSelectorInvalidator` for them. Blitz never did,
  so a state, class, id or attribute change inside a `:has()` scope changed
  nothing, and an inserted or removed element only restyled its parent.
  Krate's CSS-driven components are `:has(:checked)` rules.
- How: before the style traversal, every snapshot (each changed element has
  one, whichever API changed it) is run through the invalidator with the
  dependencies on what changed: states, classes, ids, other attributes.
  Inserted and removed elements go through the DOM mutation entry point,
  with the side effects on the neighbouring siblings. Stylo then
  invalidates exactly what each selector says: the anchor, its descendants
  or its later siblings. A state that only occurs inside `:has()` now
  counts as a style dependency, so its change is snapshotted.
- Replaces the workaround in `krate-doc` that restyled whole anchor
  subtrees after `set_checked`, `set_attribute`, `remove_attribute` and
  `focus`. Now covered as well: sibling combinators inside `:has()`,
  `:hover` and `:focus` inside `:has()`, `:has()` outside the subject,
  changes through the raw mutator, inserted and removed elements.
- Not covered: text changes for `:has(:empty)`-style selectors go through
  upstream's existing child list handling only; moving a subtree between
  parents invalidates for the insertion, not for the removal.
- Repro: `has-invalidation.html`, tests `has::*` in
  `../krate-doc/tests/it/mutation.rs` (they fail with the call removed).
- Upstreamable: yes. It is the same call sequence as Gecko's.

### 10. Baselines of inline boxes while measuring

- What: `blitz-dom` `layout/inline/layout.rs` (10 lines): an atomic inline
  that exports a baseline is laid out, not only measured, when its line is
  built during a measuring pass.
- Why: a measured box reports no baseline, so the line put its bottom edge
  on the baseline and came out taller by the font's descent than in the
  final layout. A column flex item whose last line holds an inline-flex
  button was 7.6 px too tall on 10 pages of the corpus.
- Repro: `inline-box-in-flex-item.html`, test
  `inline_box_in_a_measured_flex_item`.
- Upstreamable: yes.

### 11. Container queries

- What: `stylo` `stylesheets/rule_parser.rs` (1 line),
  `values/specified/length.rs` (6 lines and a helper),
  `properties/shorthands.toml` and `properties/shorthands.rs` (2 lines);
  `blitz-dom` `stylo/dom.rs` (`query_container_size`, about 40 lines),
  `resolve.rs` (the style and layout loop and
  `restyle_resized_query_containers`, about 50 lines), `node/element.rs` (one
  field).
- Stylo: `@container`, the `cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax` units
  and the `container` shorthand are compiled in for Gecko only. They now also
  parse in the Servo configuration when `layout.css.container-queries.enabled`
  is set, the pref that already gates `container-type` and `container-name`
  there. This is the only reason `stylo` is vendored.
- Blitz: a query container answers with the content box of its last layout
  (upstream answered "unknown", so nothing ever matched) and remembers the
  answer. After layout, the descendants of a container whose size is no
  longer the one it answered with are restyled and layout runs again, at
  most three more times.
- Limits: size containment itself is not applied (a container's size can
  still depend on its contents, which the loop bound cuts off); style
  queries and scroll-state queries are not supported.
- Repro: `container-query.html`, test `container_queries`.
- Upstreamable: the Blitz part yes. The Stylo part is a decision for Servo
  (the feature is unfinished there), so expect to carry it.

### 12. `-webkit-line-clamp`

- What: `stylo` `properties/shorthands.toml` (1 line),
  `values/specified/box.rs` (4 lines); `blitz-dom`
  `layout/inline/layout.rs` (about 20 lines), `node/text.rs` (one field);
  `blitz-paint` `render.rs` (3 lines).
- Stylo: the `-webkit-line-clamp` shorthand is enabled in the Servo
  configuration, and `display: -webkit-box` / `-webkit-inline-box` parse as
  `flow-root` / `inline-block` there (Gecko and Blink turn a clamped
  `-webkit-box` into a flow root; Chromium reports `flow-root`). Both were
  dropped before, and with them the whole clamp.
- Blitz: a block container with a clamp is as tall as its first N lines and
  the lines after them are not painted.
- Follows Chromium, not the standard: unprefixed `line-clamp` stays off
  (`layout.css.line-clamp.enabled` is not set), because Chromium 156 does
  not apply it.
- Limits: no ellipsis is drawn; the clamp applies whenever
  `-webkit-line-clamp` is set, without checking `-webkit-box-orient`; lines
  inside nested blocks are not counted.
- Repro: `line-clamp.html`, test `webkit_line_clamp`.
- Upstreamable: the Blitz part yes; the Stylo part is Servo's call.

### 13. `position: sticky`, and the scroll extent

- What: `blitz-dom` `layout/sticky.rs` (new, about 240 lines), calls in
  `resolve.rs` and `scrolling.rs`, one field in `node/element.rs`;
  `layout/mod.rs` (`extend_overflow_by_end_margin`, about 40 lines).
- Sticky: after every layout and every change of a scroll offset, each
  sticky box is moved by what the scroll offset of its scroll container (or
  of the viewport) requires for its `top`, `bottom`, `left` and `right`
  insets, without leaving its containing block. The offset is added to the
  box's location, so painting, hit testing and rectangles agree. Upstream
  lays a sticky box out as a relative one and never offsets it.
- Scroll extent: the scrollable overflow of a block scroll container now
  includes the end margin of its last in-flow child and its own end
  padding, so `scrollHeight` and the maximum scroll offset match browsers.
- What already worked upstream and is now covered by a test: `overflow:
  auto`, `scroll` and `hidden` clip, keep the content's size, report
  `scrollWidth`/`scrollHeight`/`clientWidth`/`clientHeight`, and scroll
  through `scroll_to` (`krate_doc::Doc::scroll_to`, `scroll_offset`,
  `scroll_size`, `client_size` wrap the API). Scrollbars are Blitz's
  overlay ones.
- Limits: a sticky box inside a table (a sticky `th`) is offset as a block
  would be, without the table-specific rules; `scroll-padding` and
  `scroll-margin` are not taken into account.
- Repro: `overflow-scroll.html`, `sticky-viewport.html`, tests
  `overflow_scrolling_and_sticky`, `sticky_in_the_viewport` (positions at
  six scroll offsets from Chromium).
- Upstreamable: yes.

### 14. Lengths in layout units (`stylo_taffy`)

- What: `stylo_taffy` `convert.rs` (8 lines): a pixel length handed to Taffy
  (width, margin, padding, inset, gap) is truncated to 1/64 px.
- Why: Blink does that to every used length. A `.4rem` list item margin is
  6.390625px there and 6.4px in exact arithmetic; the longest docs page
  (88,700px, 3,000 list items and paragraphs) ended 1.6px longer than in
  the browser, which put its last 700 elements outside the 1px tolerance.
- Repro: `layout-units.html`, test `lengths_in_layout_units`.
- Upstreamable: as an option, with 5 and 6 (they are the same decision:
  whether to reproduce Blink's fixed point arithmetic).

### 15. English is not looked up as a font fallback language

- What: `blitz-dom` `stylo_to_parley.rs` (`layout_locale`, about 20 lines).
- Why: performance. With a `lang` on the page, every inline formatting
  context paid a system font fallback query: fontique stores fallback
  results only for the script and language pairs it tracks, and its
  one-entry lookup cache alternates with the Han lookup Parley adds. On the
  largest docs page (5,284 elements, 1,013 inline formatting contexts) that
  was 480 of 600 ms of the first layout. English is now passed as "no
  language", which changes nothing else for it. First layout of that page:
  about 600 ms before, 200 ms after, same boxes.
- Limits: a page in another language still pays the query per paragraph.
- Upstreamable: the real fix is in fontique (cache every result, or keep
  more than one entry); this is a workaround until then.

### 16. `:focus-visible`

- What: `blitz-dom` `stylo/dom.rs` (one line): `:focus-visible` matches an
  element whose state has `FOCUSRING`. Upstream answered `false` always, so
  the pseudo-class never matched although `Node::focus` sets the bit.
- Why: the pages style keyboard focus with `:focus-visible`. `krate-doc`
  clears the bit after a focus that came from the pointer on anything but a
  text field (`Doc::ui_event`), which is the rule browsers apply.
- Test: `../krate-doc/tests/it/input.rs`, `focus_visible_only_from_keyboard`.
- Upstreamable: yes, with the pointer rule moved into `set_focus_to`.

### 17. Painting a region around the viewport

- What: `blitz-paint` `lib.rs` (`paint_scene_overscan`, about 25 lines) and
  `render.rs` (a flag and the canvas background rectangle).
- Why: the window paints through a cache of tiles aligned to the page, so
  it records whole tiles: a region that starts up to a tile before the
  viewport's corner. `paint_scene` takes the offset of the viewport inside
  the target but starts the canvas background at that offset, which leaves
  the part before it unpainted and made every tile of the first row and
  column change with each scroll step.
- Upstreamable: as a general "paint this page rectangle" entry point.

### 18. A click inside a focusable element keeps the focus

- What: `blitz-dom` `events/pointer.rs` (`handle_click`, about 15 lines).
- Why: a click that no default action claimed cleared the focus, so a
  `button` or an element with `tabindex` lost the focus on the release of
  the press that had focused it. Browsers clear the focus only for a click
  outside every focusable element.
- Test: `../krate-doc/tests/it/input.rs`, `focus_visible_only_from_keyboard`.
- Upstreamable: yes, together with focusing on press (which `krate-doc`
  does in `Doc::pointer_down`).

### 19. The default size of an SVG without one

- What: `blitz-dom` `layout/mod.rs` (about 10 lines): an SVG with no `width`,
  no `height` and no `viewBox` has no intrinsic size and no intrinsic ratio,
  so it takes the default object size, 300 by 150.
- Why: upstream gave it the size `usvg` resolves for such a tree (100 by
  100) and that ratio, so an `svg` a script creates and sizes by CSS width
  alone came out square. The docs theme measures its table-of-contents rail
  with one: 32px wide, it was 32px tall here and 150px in browsers.
- Repro: `svg-default-size.html`, test `svg_without_size_or_view_box`.
- Upstreamable: yes.

### 20. `:modal`

- What: `blitz-dom` `stylo/dom.rs` (one line): `:modal` matches an element
  whose state has `MODAL`. Upstream answered `false` always.
- Why: `krate-script` sets the bit in `showModal()`, and `krate-doc`'s
  `ua.css` positions `dialog:modal` as Chromium's sheet does. There is still
  no top layer and no `::backdrop`.
- Test: `../krate-script/tests/it/dom.rs`, `modal_dialog`.
- Upstreamable: yes.

### 20b. `:popover-open`

- What: `blitz-dom` `stylo/dom.rs` (one line): `:popover-open` matches an
  element whose state has `POPOVER_OPEN`. Upstream answered `false` always.
- Why: `krate-doc`'s top layer (`toplayer.rs`) sets the bit when a popover
  opens, for both page logic tiers, and its `ua.css` styles popovers with
  Chromium's rules.
- Also `Node::containing_block` (`node/node.rs`) no longer answers a node
  that was dropped: a popover nested in another and closed kept the link to
  an anonymous block the engine had rebuilt, and every walk up the
  containing blocks (geometry, `offsetParent`) then indexed a freed slot.
- Test: `../krate-doc/tests/it/toplayer.rs`.
- Upstreamable: yes.

### 21. `scroll-margin` and `scroll-padding`

- What: `stylo` `properties/longhands.toml` and `properties/shorthands.toml`
  (one line per property): the `scroll-margin` and `scroll-padding`
  longhands and shorthands are no longer limited to the Gecko configuration.
- Why: they were not parsed, so their computed values could not be read.
  `krate-script` uses them where browsers do: `scrollIntoView` and fragment
  navigation. The docs theme keeps headings clear of its sticky header with
  them; without, a table-of-contents link landed 144px too far.
- Layout itself does not read them (there is no scroll snapping).
- Upstreamable: a decision for Servo, as with 11 and 12.

### 22. `position: fixed` against the viewport

- What, in `blitz-dom`: `Node::is_viewport_fixed`, `viewport_fixed_offset`
  and `is_root_box` (`node/node.rs`, about 40 lines); the walks that turn a
  box's place in its containing block into a place in the page add the
  viewport's scroll back for such a box (`physical_unrounded_geometry` in
  `document.rs`, `Node::absolute_position`); the two places that already
  cancelled the scroll for painting and hit testing use the new test
  (`layout/paint_tree.rs` `hoisted_child_position`, `Node::hit_inner`);
  `element_from_point` adds the viewport's scroll before it calls `hit`,
  which takes page coordinates; `layout/sticky.rs` treats a sticky box
  inside a viewport-fixed box as never scrolled by the viewport.
- What, in `blitz-paint`: `render.rs` uses the same test for the paint
  children of the root, and with `paint_scene_overscan` brackets everything
  a viewport-fixed box draws with a marker (`FIXED_MARK`, a clip layer of a
  fixed, far too large rectangle) that `krate-doc`'s tile cache takes out
  again to split a frame into layers.
- Why: layout already placed a fixed box against the viewport, or against
  the nearest ancestor with a transform, a filter, `contain: paint` or
  `will-change: transform` (Taffy hoists it there). But the engine decided
  whether a fixed box stays put by asking whether its containing block has
  no containing block, and the root element's layout parent is the document
  node: the answer was always no. So `getBoundingClientRect` moved with the
  scroll (the docs sidebar at -544 instead of 56), a fixed box with a
  `z-index` scrolled away when painted, and `elementFromPoint` tested the
  unscrolled page.
- The layers: the tile cache (`crates/krate-doc/src/tiles.rs`) keeps
  commands of fixed boxes apart from those that scroll, in paint order, and
  rasterizes them into tiles aligned to the viewport. A scroll step then
  rasterizes the page tiles that come into view and nothing else. A fixed
  box painted inside another layer (an ancestor's opacity or clip) keeps
  its place in the paint order and is rasterized with the page.
- Open: positioned boxes with `z-index: auto` are painted by their
  containing block in tree order, not in one pass over the stacking
  context, so a fixed box hoisted to the root paints over a later sticky
  or relative box further down the tree where the two overlap (the last
  hit of `fixed.html` at scroll 2000: Chromium answers the sticky box).
- Repro: `fixed.html`, `fixed-sticky.html`; tests `fixed_positioning`,
  `sticky_inside_fixed` (`tests/repro.rs`), `fixed_layers_equal_one_raster`,
  `scrolling_under_fixed_boxes_reuses_tiles` (`tests/tiles.rs`).
- Upstreamable: the `blitz-dom` part yes, it is a bug fix (the root test).
  The marker is ours: upstream would want layers as a concept of the
  painter.

### 23. The chosen option of a select

- What: `blitz-dom` `node/node.rs` (`select_options`), `blitz-paint`
  `render.rs` and `render/form_controls.rs` (`is_native_select_label`).
- `select_options` reads the selectedness of an option from state when it
  has any (`SpecialElementData::CheckboxInput` on the `option`, with
  `ElementState::CHECKED`, so `option:checked` matches) and from the
  `selected` attribute otherwise. The option a closed select shows is the
  last selected one, else the first that is not disabled by itself or by
  its `optgroup`. Before, the first option with the attribute showed and a
  choice a script or the user made was never drawn.
- The label of a select is held in a text editor; the painter draws
  neither a caret nor a selection in it.
- Why: `krate-doc` (`select.rs`) keeps the choice in the document, so that
  the list the renderer draws, a host without a script engine and the
  script layer all see and change the same state.
- Limits: a list box (`multiple`, or `size` above one) is still laid out
  and drawn as a closed select; its options are not shown in the page.
- Repro: `../krate-doc/tests/select.rs`.
- Upstreamable: the selection rule yes. Upstream would want its own place
  for the state rather than the checkbox slot.

### 24. A resolve with nothing to do

- What: `blitz-dom` `resolve.rs` (`needs_resolve`, `needs_resolve_at`,
  the start of `resolve`), `document.rs` (`resolved_geometry`,
  `resolved_time`, `animations_started`),
  `stylo/traversal.rs` (whether a restyle started animations).
- `resolve` first asks whether anything needs style or layout: a restyle
  hint, a snapshot or damage under the root element, changed style sheets
  or device, images or boxes waiting, the whole-tree transform flag,
  sub-documents, a scroll animation, no resolve yet, and animations when
  the animation clock moved since the last resolve or the last resolve
  started some (a transition shows its value from the restyle after the
  one that started it). When nothing does, it only does what follows the
  scroll offsets, as a whole resolve would: when the geometry changed, the
  scroll offsets are clamped, sticky boxes move and the hovered element is
  found again.
- The document node's `dirty_descendants` flag is not asked: the style
  traversal starts at the root element and never clears it.
- Why: every layout read of a script (`getBoundingClientRect`, an
  `IntersectionObserver` check) resolves the document. A page whose
  scroll listener reads the rectangle of 50 headings walked the whole tree
  about 200 times a frame, 1.7 ms each (320 ms a frame on the largest docs
  page).
- Check: with `KRATE_DOC_VERIFY_RESOLVE` set, a skipped resolve that left
  nothing to do (the hover it found again can leave a restyle for the next
  one, as a whole resolve does) is followed by the whole one, which must
  leave every box, scroll offset, paint list, computed value and the hover
  as they were (it panics otherwise). The viewers pass it scrolling and
  changing the pages of `examples`, `web` and `native-tasks`.
- Repro: test `a_scroll_step_restyles_nothing_and_rasterizes_only_new_page_tiles`
  (`../krate-doc/tests/it/tiles.rs`).
- Upstreamable: yes, as a dirty check.

### 25. Box construction skips clean subtrees

- What: `blitz-dom` `resolve.rs` (`resolve_layout_children`).
- A subtree without damage (no damage on the node, no damaged
  descendants, not an anonymous box) is not walked: its layout children
  were collected before and nothing in it changed. The same subtrees
  `propagate_damage_flags` skips.
- Why: the walk visited every node of the document on every resolve, a
  fifth of the cost of a resolve after a one-element change.
- Upstreamable: yes (the code had it commented out).

### 26. Overscan culls with a margin

- What: `blitz-paint` `render.rs` (`OVERSCAN_CULL_MARGIN`).
- With `paint_scene_overscan`, elements are culled against the region
  grown by 256 device pixels. Before, the cull rectangle had the region's
  size but started at the viewport's corner, so the part of the region
  above and left of the viewport was culled, by an amount that changed
  with the scroll offset.
- Why: the tile cache keys a tile by the commands that can reach it, with
  generous bounds (a glyph run reaches twice its font size). An element
  culled at one scroll offset but not at the next changed the key of tiles
  it does not draw into, and about one page tile in four was rasterized
  again while scrolling. It also changes pixels in one case: a backdrop
  blur at the top of the viewport now reads the content above it, which was
  left out depending on the scroll offset (at most one level of a channel,
  in the 15 rows under the top of the viewport, on 9 of 88 renders of the
  fidelity pages).
- Upstreamable: no; it belongs with the overscan painter of patch 22.

### 27. Only boxes that changed are rounded

- What: `blitz-dom` `layout/round.rs` (new), the mark in `layout/mod.rs`
  (`compute_child_layout_internal`) and `layout/table.rs`, a field of
  `LayoutData`, `layout/sticky.rs`.
- `taffy::round_layout` visits every box after every layout pass, also when
  the whole layout came out of the caches. A box now remembers where it was
  when it was rounded and whether its layout algorithm ran since; below a box
  for which neither changed nothing is visited. The arithmetic is Taffy's.
- A sticky box that moved is rounded where it is now, with what is in it.
  Before, its offset was added to the rounded place and the next resolve
  rounded it, by a pass over the whole document for every scroll step.
- Why: 38 percent of a scroll step over a list of 10,000 rows, where the
  hovered row changes with every step.
- Check: with `KRATE_DOC_VERIFY_RESOLVE` each of these is followed by
  `taffy::round_layout`, which must change nothing.
- Repro: tests `boxes_are_rounded_where_they_are_now`,
  `a_sticky_box_is_rounded_where_it_sticks` (`../krate-doc/tests/it/work.rs`).
- Upstreamable: yes, best in Taffy.

### 28. Sticky boxes are known

- What: `NodeTree::sticky`, filled by `Node::record_out_of_flow`, which sees
  every new primary style; `BaseDocument::sticky_boxes`.
- Upstream of this patch (13) every scroll step looked at every node twice to
  find them. They now come outer boxes first, by depth, which the order of the
  slots only promised.
- Check: with `KRATE_DOC_VERIFY_RESOLVE` all nodes are searched as before and
  no sticky box may be missing.
- Upstreamable: with patch 13.

### 29. Children that are elsewhere are not looked at

- What: `blitz-dom` `layout/paint_index.rs` (new), `Node::hit_inner`;
  `blitz-paint` `render.rs` (`draw_children`).
- A node with 64 children or more keeps the area of each run of 32 of its
  paint children, until one of them changes. The hit test and the painter
  look only at the runs that can be under the point or in the clip rectangle.
  A child that moves without a layout (sticky, fixed, absolute, a scroll
  container, one with hoisted content) counts as being everywhere.
- Why: both went through all rows of a long list on every scroll step.
- Repro: test `a_scroll_step_looks_at_what_is_near`.
- Upstreamable: yes.

### 30. The place among the siblings, and the base URL

- What: `Node::child_index` remembers its answer; a search corrects that of
  all siblings. `BaseDocument::base_href` and the list of `<base>` elements.
- Why: Stylo walks to the next sibling by asking for the place first, so a
  selector query over n siblings took n * n / 2 steps; and the script engine
  ran such a query for `document.baseURI`, which every URL of a link needs.
  Together 35 percent of the load of the largest docs page.
- Repro: tests `a_walk_over_siblings_searches_once`,
  `the_base_url_is_that_of_the_first_base_with_one`, and in `krate-script`
  `links_resolve_without_a_search_for_base`.
- Upstreamable: the place yes.

### 31. Counts of work

- What: `blitz-dom` `work.rs` (new), `NodeTree::work`: how many boxes were
  rounded, hit tested, painted and so on, for tests that a change does not cost
  the size of the document.
- Upstreamable: no.

### 32. Boxes that stick to the viewport

- What: `StickyState::stuck`, `Node::is_stuck_to_viewport`; `blitz-paint`
  `render_node` puts the marker of patch 22 around such a box too;
  `BaseDocument::snap_sticky_box`.
- While a sticky box keeps its distance from the edge of the viewport, it is
  painted into a layer of its own like a fixed one, so that its tiles stay
  valid while the page scrolls. The tile cache makes the backdrop of a layer
  with a `backdrop-filter` out of the tiles under it.
- Layout rounds to CSS pixels, the viewport scrolls by pixels of the device.
  A stuck box is put on the pixel of the device, or at two pixels for one of
  CSS it would step to and fro by one while it sticks.
- What is in it is rounded from its place in the viewport (`StickyState::view_y`),
  which stays the same while the page scrolls by parts of a CSS pixel. Rounded
  from the place in the page, a centred link stepped by a pixel at 125 percent.
- Why: on the docs pages the header with its blurred backdrop and the two
  sidebars were rasterized again with every scroll step, 30 percent of the
  processor time of all threads for the blur alone.
- Changes pixels: colors mixed in a layer and then put over the page differ by
  one level here and there from those mixed at once, as they do for fixed
  boxes; the blur no longer sees what is above the viewport.
- Repro: tests `a_bar_that_sticks_keeps_its_tiles`,
  `a_composited_backdrop_is_that_of_the_page` (`../krate-doc/tests/it/tiles.rs`),
  `what_is_in_a_stuck_box_does_not_shake` (`../krate-doc/tests/it/work.rs`).
- Upstreamable: no; it belongs with patch 22.

### 33. Whether anything moved

- What: `NodeTree::moves`, `verifying`.
- The window skips a frame when nothing was styled, laid out, moved or asked
  for a redraw since the last one. `moves` is the geometry generation without
  the steps of the resolves that `KRATE_DOC_VERIFY_RESOLVE` adds.
- Upstreamable: no.

### 34. Steps of a wheel are animated

- What: `blitz-dom` `scrolling.rs` (`WheelState`, `scroll_by_wheel`,
  `resolve_wheel_scroll`), `events/wheel.rs`, `BaseDocument::set_smooth_wheel`.
- With it on, a turn of a wheel moves the page over a few frames and the next
  turn moves the end, as in GTK and Chromium. The offset covers the same part of
  what is left in the same time, on the clock of the frames, not the system's.
  The first scroller that can go there takes all of a step. Off by default.
- Repro: test `steps_of_a_wheel_are_animated` (`../krate-doc/tests/it/input.rs`).
- Upstreamable: yes.

### 35. The rectangle of a scrolled container

- What: `BaseDocument::border_box_geometry`, used by
  `get_client_bounding_rect` and for the origin of transforms.
- Why: the walk up the containing blocks started by taking off the scroll
  offset of the box itself, so `getBoundingClientRect` of a container that was
  scrolled by 390 pixels was 390 too high.
- Repro: test `wheel_scrolls_nested_container_then_chains`.
- Upstreamable: yes.

### 36. Style sheets paint inline SVGs

- What: `blitz-dom` `node/serialize.rs` (`computed_svg_style`).
- An inline `<svg>` is drawn by usvg from a copy of its source, which knows
  nothing of the style sheets of the page. The copy now has the computed fill,
  stroke, opacity and `display: none` of each element in its `style`, where they
  are not those it inherits. Colors are written as sRGB, which usvg can read.
  For SVGs with text, the copy carries the computed font size in CSS
  pixels at the root and where it changes. Definitions and symbols keep
  relative sizes for each instance. Text-free icons keep their sizes.
- Why: a path with `fill: none` from a class was filled black. The docs draw the
  line beside the table of contents that way.
- Limits: `transform` and other text properties from style sheets remain
  outside this conversion.
- Repro: `svg-styled.html`, test `svg_painted_by_style_sheets` and the
  document tests in `svg_fonts.rs`.
- Upstreamable: yes.

### 36a. Viewport rectangles of inline SVG text

- `blitz-dom/src/mutator.rs` preserves the editor during a compiled
  `moveBefore`. Both forms of DOM insertion reset scroll offsets.
  Ordinary insertion blurs the active control before reparenting.
- `blitz-dom/src/layout/construct.rs` and `node/svg.rs` associate the text
  boxes shaped by usvg with the DOM nodes in document order. An inline
  SVG otherwise has only one layout box for the whole image.
  A failed parse keeps the last image for painting and discards its
  text index until a successful parse can rebuild it.
- In `document.rs`, `get_transformed_bounding_rect` maps their corners from
  SVG user units through the SVG viewport and CSS transforms.
- In `util.rs`, if the system serif alias names an unavailable face, the
  SVG font database selects an installed fallback. This keeps labels
  without an explicit font family in both the picture and the text index.
- Only whole `<text>` elements with one rendered text node per source
  element and the default object fit are covered. SVGs with instances
  or markers retain the old behavior. Local `getBBox` coordinates and
  text advances need separate support.
- Reproduced by the document tests in `svg_geometry.rs`.

### 37. Key bindings of macOS

- What: `blitz-dom` `events/keyboard.rs` (`set_key_commands`,
  `apply_key_command`), `node/text.rs` (`apply_apple_standard_keybinding`),
  `document.rs` (one field).
- A window can say what the next key does in a text field, as the commands
  AppKit gives for it. They take the place of the usual action of the key and
  only run when no listener of the page prevents it. Without them nothing
  changes.
- Fixed in the commands: `moveToLeftEndOfLine:` went to the start of the text,
  `moveToEndOfDocumentAndModifySelection:` did not select, `yank:` cut the
  selection where it has to put back what Control and K deleted, and a line
  break got into a field of one line.
- Test: `system.rs` of `../krate-native-renderer/tests/it`.
- Upstreamable: the fixes yes, the hook as a field of the key event.

### 38. Wheel events that do not scroll

- What: `blitz-dom` `events/wheel.rs`, `events/keyboard.rs`
  (`set_wheel_scrolls`), `document.rs` (one field).
- Why: a pinch on a trackpad is told to the page as a wheel with Control held,
  as Chromium does, and must not scroll.
- Test: `a_swipe_keeps_its_axis_and_a_pinch_scrolls_nothing`.
- Upstreamable: no; upstream would add an event for the pinch.

### 39. `ui-serif`, `ui-sans-serif`, `ui-monospace` and `ui-rounded`

- What: `blitz-dom` `stylo_to_parley.rs` (`ui_font_family`).
- Stylo knows none of these generic families and takes them for names. They are
  those of Parley now, whose fonts `../krate-doc/src/fonts.rs` sets on macOS.
  Elsewhere they have none and are passed over, as before.
- Upstreamable: yes.

### 40. A script that reads the layout does not look for the hovered element

- What: `BaseDocument::resolve_for_script`.
- After a scroll the element under the pointer is another one. Every resolve
  looked for it, also those that a layout read of a script asks for, so that a
  script that scrolls and reads in turns restyled the hover each time. The next
  resolve of a frame does it now, as in browsers.
- Upstreamable: yes.

### 41. Style sheets without the tables of legacy encodings

- What: `decode_css` in `blitz-dom` `net.rs`, in place of
  `Stylesheet::from_bytes`.
- Why: the tables of `encoding_rs` took 150 KB of every app, and Krate writes
  UTF-8. UTF-16 with a byte order mark is read too, and what is not UTF-8 is
  taken for windows-1252.
- Limits: `@charset` is not looked at, so a style sheet in another legacy
  encoding shows wrong letters in its strings.
- Repro: test `style_sheets_in_other_encodings` (`../krate-doc/tests/it/sheets.rs`).
- Upstreamable: no.

### 42. Which nodes changed

- What: `BaseDocument::watch_changes`, `take_changes`, `note_change`; the calls in
  `mutator.rs`, `snapshot_node_and`, `with_text_input` and
  `clear_damage_and_dirty_flags`.
- While somebody watches, the ids of nodes whose attributes, state, text, style or
  list of children changed are written down. The accessibility tree of
  `../krate-doc/src/ax` looks only at those. Without a watcher each change costs
  one test of an `Option`.
- Repro: tests `nothing_is_written_down_while_nobody_listens`,
  `a_change_costs_what_it_changed` (`../krate-doc/tests/it/ax.rs`).
- Upstreamable: as an idea; upstream has a provider for devtools that hears less.

### 43. Where a text node is in a layout

- What: `TextLayout::sources` (`node/text.rs`, filled by `layout/inline/build.rs`).
- A paragraph is laid out as one text, and nothing said which part of it a text
  node became. White space between two nodes belongs to the first.
- Repro: test `text_is_read_by_line_word_and_character`.
- Upstreamable: yes.

### 44. Text that is composed is underlined

- What: `blitz-paint` `render.rs`, before the caret of a field.
- Repro: test `what_is_composed_is_underlined_and_the_caret_is_told`
  (`../krate-native-renderer/tests/it/compose.rs`).
- Upstreamable: yes.

### 45. The box of something that is not rendered any more

- What: `Node::inline_root_ancestor` ends when a parent in the layout is gone.
- Why: what got `display: none` keeps the number of the anonymous box it was in,
  and asking where it is panicked.
- Repro: test `the_tree_keeps_up`.
- Upstreamable: yes.

### 46. Keys without a focus

- What: `blitz-dom` `events/driver.rs`.
- The target of a key press is the `body` when nothing has the focus. It was the
  `html` element, so that a page that looks whether `event.target` is the body, as
  keyboard shortcuts do, took it for something else.
- Repro: test `keys_without_a_focus_go_to_the_body` (`../krate-doc/tests/it/input.rs`).
- Upstreamable: yes.

### 47. Damage of colours

- What: `stylo` `properties/longhands.toml` (`servo_restyle_damage` of 78 longhands),
  `blitz-dom` nothing.
- Border colours and radii, shadows, scroll margins, the parts of `transition` and
  `animation` and the like had the default, which lays the element out again. A theme
  that changes the colour of borders laid out the whole page twice.
- Tables with collapsed borders look colours up when they are painted (patch 4).
- Repro: `colours_change_without_layout` (`../krate-doc/tests/it/incremental.rs`, as the
  other tests of the patches from here on).
- Upstreamable: yes.

### 48. Style threads for large changes

- What: `stylo` `driver.rs` (`traverse_dom_adaptive`), `matching.rs` (animations);
  `blitz-dom` `stylo/traversal.rs`, `node/shared.rs` (new), `config.rs` is as it was.
- With `StyleThreading::Parallel` a traversal starts on the calling thread and goes on
  with the threads of Stylo's pool from the first depth of the tree with 48 elements
  or more. Upstream wakes a thread for every change of a class.
- The thread that asks for the pool first is none of its threads (`global_style_data.rs`,
  `parallel.rs`, `scoped_tls.rs`). Upstream makes it the first one: while it waited for its
  texts (patch 54) it styled for the document of another thread, whose traversal kept its
  sharing cache borrowed, and its own next traversal panicked. The calling thread now works
  beside the pool, with the context it began with. The pool has one thread less for it.
- What several threads write to one node (`selector_flags`, the size a container query
  was answered with) is atomic. It was in a `Cell`.
- An element without animations does not take the lock of all animations three times.
- The invalidator goes through the list of the children and not from sibling to
  sibling (`invalidation/element/invalidator.rs`).
- Repro: `a_large_change_reaches_every_element`, `a_document_waits_only_for_itself`
  (`threads.rs`).
- Upstreamable: yes.

### 49. Animations that only go on

- What: `stylo` `matching.rs` (`finish_animation_tick`, `replace_rules_internal`),
  `traversal.rs`, `data.rs`, `invalidation/element/restyle_hints.rs`; `blitz-dom`
  `stylo/traversal.rs`.
- While no animation of an element begins or ends, a frame replaces its animated
  values and cascades once. Before, it matched all selectors and cascaded up to three
  times, to find out whether other transitions start.
- A transition that was started does not ask for one more resolve: the element was
  styled with its first value. An animation still does.
- Repro: `a_transition_goes_on_without_new_ones`.
- Upstreamable: yes; Gecko has a traversal of its own for this.

### 50. Styles that use custom properties are shared

- What: `stylo` `rule_cache.rs`, `properties/cascade.rs`, `custom_properties_map.rs`,
  `sharing/mod.rs`.
- The properties that do not inherit are taken from another element with the same
  rules also when they use `var()`, as long as both have the very same map of custom
  properties. Upstream parses and computes them anew for each element. Without styles
  for visited links, links share their styles like other elements.
- Upstreamable: yes.

### 51. Marks of the nodes, side by side

- What: `blitz-dom` `marks.rs` (new) and its use in `stylo/dom.rs`, `resolve.rs`,
  `layout/damage.rs`, `layout/construct.rs`, `layout/list.rs`, `layout/round.rs`,
  `layout/paint_tree.rs`; `stylo` `dom.rs` and `traversal.rs` (`children_to_look_at`).
- Every pass of a resolve went through all children of every box above a change and
  read four places in memory for each. The marks of all nodes are side by side, and
  the passes only look at nodes whose mark says that something may be there.
- Upstreamable: as an idea.

### 52. Children that did not change are laid out as one

- What: `blitz-dom` `layout/block_runs.rs` (new), its call in `layout/mod.rs`.
- For a block container with 128 children or more, runs of children that did not
  change go to Taffy's block layout as one box of the height they had, and are moved
  afterwards. The algorithm is Taffy's.
- `Layout::order` is not kept: nothing read it, and it changed for all children after
  a new one.
- Limits: not for flex and grid containers and tables, right-to-left containers, rows
  that are moved from their place (`top` and so on), nor while the width is measured.
- Repro: `a_row_costs_a_row`, `lists_are_as_if_made_with_their_changes`.
- Upstreamable: best in Taffy.

### 53. Construction stops at boxes

- What: `blitz-dom` `layout/damage.rs` (`BOX_CHANGED`), `Node::contains_construction`,
  `mutator.rs`, `layout/list.rs`.
- Damage says whether the box itself is another one or only what is in it. Only the
  former, and the contents of inline boxes, `display: contents`, tables, options and
  pictures, make the box above list its children again. Before, a changed text made
  every ancestor do it.
- List markers are kept while their text and style are the same, and items next to
  each other share the shaped marker.
- Repro: `what_a_box_contains_stays_its_own_affair`, `markers_follow_their_items`.
- Upstreamable: yes.

### 54. Text is shaped by the style threads

- What: `blitz-dom` `resolve.rs` (`Shaper`), `document.rs`; feature `parallel-construct`.
- From 32 changed texts on they are shaped by the threads of the style traversal and not
  by a second pool, and by the calling thread beside them. A new font renews the font
  contexts of all threads.
- Upstreamable: yes.

### 55. A computed style without text

- What: `blitz-dom` `resolved_style.rs` (`with_computed_style`).
- The script engine asks for `display`, `position` and `overflow` of every observed
  element and all around it with every frame, and compared texts.
- Upstreamable: yes.

### 56. What a change left out

- What: `blitz-dom` `resolve.rs` (`verify_changed_layout`).
- With `KRATE_DOC_VERIFY_RESOLVE` the document is constructed and laid out from the
  start after every resolve of a change, and every box, scroll offset, paint list
  and style must be as the change alone left them.
- Upstreamable: as a debug check.

### 57. What editing needs of the document

- What: `blitz-dom` `live.rs` (new: places that follow changes of the tree, and what
  is painted of a selection), `document.rs` (`set_own_selection`, `hold_clicks`,
  `set_text_input_later`, `pressed_node`), `mutator.rs`, `events/`, `node/`,
  `resolve.rs` (`Work::resolved`); `blitz-paint` `render.rs` (selection, caret, lists).
- Why: `krate-doc` keeps the selection, undo and dragging itself, as a browser does:
  the engine's own selection by the pointer is off, and a field takes a value from a
  script without being laid out each time.
- Repro: `../krate-doc/tests/it/editing.rs` and
  `../krate-script/tools/scriptdiff/editing`.
- Upstreamable: in parts.

### 58. A point in what a box cuts off

- What: `Node::hit_inner` finds nothing outside a box whose `overflow` is not
  `visible`.
- Why: what is scrolled out of a box was still hit below it, wherever nothing else
  was: a click or a dragged selection reached text that is not seen.
- Repro: test `nothing_is_hit_in_what_is_cut_off` (`../krate-doc/tests/it/editing.rs`).

### 59. Text decoration lines and synthetic bold

- What: `blitz-paint` `text_decorations.rs`, `text.rs`.
- A solid decoration line is filled as whole pixels; `auto` underlines leave
  Chrome's gap; no line under white space hanging at a line end; a colour made
  of `currentColor` (`color-mix`) keeps its alpha; a bold face that no font has
  is made by thickening the regular one, as Skia does.
- Test: `text.rs` of `../krate-doc/tests/it`.

- Upstreamable: yes.

### 60. Scrollbars as the platform has them

- What: `blitz-dom` `scrollbars.rs` (new), `blitz-paint` `render/scrollbars.rs` (new),
  hit testing, pointer events, scroll extents, `stylo_taffy` `ScrollbarRoom`, and in
  `stylo` the `::-webkit-scrollbar` pseudo-elements (`servo/selector_parser.rs`).
- Classic bars take room in layout, also the page's; `scrollbar-width`,
  `scrollbar-gutter`, `scrollbar-color`, `::-webkit-scrollbar` and text areas.
- Upstream has overlay thumbs only.
- Repro: `../krate-doc/tests/it/scrollbars.rs`.
- Upstreamable: the model, as an opt in.

### 61. Layout that differed from Chromium

- What: `blitz-dom` `counters.rs` (new, CSS counters in `content`), `cssom.rs`
  (`font_face_css`, for `document.fonts`), `layout/inline/strut.rs` (min-content
  of padded inlines), `layout/table.rs` (a box that is no table part builds its
  own boxes), `layout/paint_tree.rs` (hoisted boxes in tree order).
- Repro: `../krate-doc/tests/it/layout_parity.rs`.
- Upstreamable: yes, all but the min-content quirk is plain CSS.

### 62. Lists of boxes and nodes that are gone

- What: `blitz-dom` `resolve.rs` (`check_layout_lists`; the debug assertion reads
  only lists in reach; a skipped child gets its `layout_parent` back),
  `document.rs`, `layout/mod.rs` (`display: none` before the table path).
- A list in reach that names a removed node is mended and logged, not fatal.
  `KRATE_DOC_VERIFY_RESOLVE` reads all of them and panics.
- Repro: `../krate-doc/tests/it/box_lists.rs`.
- Upstreamable: the `display: none` table.

### 63. Selectors of scripts are parsed once

- What: `blitz-dom` `query_selector.rs` (`selector_list`, about 20 lines).
- `closest`, `matches_selector` and the queries keep the parsed selectors by their
  text, 128 at most.
- Why: a page asks for the same few with every event; parsing was two thirds of a
  `closest`.
- Repro: test `selectors_are_kept_by_their_text` (`../krate-doc/tests/it/dom.rs`).

### 64. Which change builds which box

- What: `blitz-dom` `layout/{construct,damage,table,mod}.rs`, `resolve.rs`, `marks.rs`,
  `Node::forget_own_box`.
- A box lists what is in it: it is built again for a change in it, stopping at boxes
  (53). What a node listed is forgotten when it stops being a box (part of a line, a
  table's row or group, `display: contents`, asked to be built and was not), and a
  node listed without a list is built although nothing changed in it.
- A table is built from the styles of all it lays out, anonymous cells and captions
  too, and from its spacing.
- `display: contents` passes `order` on to the flex or grid box, its pseudo-elements
  are made before the box it is in is classified, and a row group that has it keeps
  its rows. Pseudo-elements deep in a line are made.
- A layout beside floats, or one that left floats to the boxes after it, is not kept:
  the cache has no floats in its key.
- Repro: `../krate-doc/tests/it/boxes.rs`, `box_lists.rs`.
### 65. Drawing records what is near

- What: `blitz-paint` `render.rs` (`lines_near`, paths of layers),
  `render/background.rs` (`draw_solid_bg`).
- Of a text with many lines only those near the area that is drawn are recorded:
  a long block of code cost all of its lines with every frame it showed in.
- The outlines of a box for a `clip-path`, a filter or a background are made when
  there is one, and not for every box.
- Test: `lines_far_from_the_window_are_not_recorded` in `tiles.rs` of
  `../krate-doc/tests/it`.
- Upstreamable: yes.

### 66. Text read for a selection is counted

- What: `blitz-dom` `work.rs` (`read`, `count_read`).
- `krate-doc` counts the nodes it reads for the caret and the selection, as the
  engine counts its own work.
- Test: `a_change_after_a_click_reads_no_other_text` in `incremental.rs` of
  `../krate-doc/tests/it`.
- Upstreamable: no.

### 67. Items of a list share their bullet

- What: `blitz-dom` `node/element.rs` (`ListItemLayoutPosition`), `layout/list.rs`.
- The shaped bullet of an item was copied twice for the item after it.
- Repro: none, the boxes are the same; 3% of the time that 1,000 new items take.
- Upstreamable: yes.

### 69. What a change leaves behind

- What: `blitz-dom` `layout/{mod,damage,table,round,construct}.rs`,
  `layout/inline/layout.rs`, `scrolling.rs`, `marks.rs`, `tree.rs`, `node/node.rs`,
  `resolve.rs`; `blitz-paint` `render/background.rs`.
- A layout made beside floats is kept with how the floats lie from the box, and
  dropped when they lie otherwise; a box that places floats keeps none (instead of
  keeping none for any box near one, which laid out all that followed a float).
- A measurement of a line places no box.
- A table in a table and in no cell is laid out in one; the row made for a box that
  is its own does not write its place over the box's; a column keeps no lists.
- An image or canvas is drawn as one thing whatever its `display` says (one with a
  child and `display: table` ended the program); nothing in a column is a box.
- What is hidden, or in an element drawn as one thing, has no layout. A hidden
  scroll container keeps its position and reports none, as in Chromium.
- Repro: `../krate-doc/tests/it/boxes.rs`, `incremental.rs`, `box_lists.rs`.
- Upstreamable: yes.

### 68. `prefers-reduced-motion` and `prefers-contrast`
Stylo's servo build knows neither, so a sheet inside `@media (prefers-reduced-motion: no-preference)` never applied. `servo/media_features.rs` has both, answered from a process-wide setting that `set_preferences` changes (`krate_doc::set_preferences`). The list is a `LazyLock`, because the two names are no static atoms.

### A cloned style element has its own sheet

- What: `blitz-dom` `node/element.rs` (`Clone for SpecialElementData`).
- A clone shared the sheet of its original. Removing the clone took the sheet of
  the original out of the cascade, and removing that one then panicked.
- Repro: clone an element that holds a `<style>`, remove the style of the clone,
  then the original.
- Upstreamable: yes.

### 70. The sizes a box was asked for are a list

- What: `blitz-dom` `layout/cache.rs` (new, after `taffy::Cache`), `node/element.rs`
  (`LayoutData::cache`).
- `taffy::Cache` has room for nine sizes in each box, 360 bytes. Most boxes of a
  page are never asked for one. What is found and what is replaced is the same.
- Test: `as_the_cache_of_taffy` in `memory.rs` of `../krate-doc/tests/it`.
- Upstreamable: to taffy.

### 71. Touch events are the application's

- What: `events/driver.rs`, `events/pointer.rs` (`TouchPan`, `touch_pan_axes`,
  `start_pan`, `pan_move`, `end_pan`). The engine sends no touch events of its own,
  and a pen makes mouse events as a mouse does.
- Why: a browser tells `touchstart`, `pointercancel` and the mouse events of a tap
  in an order, and at targets, that only who follows the fingers knows.
- Repro: `../krate-doc/tests/it/input.rs`.
- Upstreamable: the public pan.

### Date and time fields

- What: `datefield.rs`, `datefield/locale.rs`; an internal shadow root per field.
- Inputs of type date, time, datetime-local, month and week were empty boxes. They
  have segments edited by keyboard as in Chromium, in the order of the system's
  language, with `min`, `max`, `step` and `readonly`. The value a user or script
  gives is kept beside the `value` attribute. The picker is krate-doc's
  (`picker.rs`), shown in a popup where the toolkit has surfaces.
- A click on a label whose control it came from is not given to the control again:
  a date (or range) input inside its label overflowed the stack.
- Repro: `../krate-script/tests/it/shadow.rs`, `../krate-script/tools/scriptdiff` (dates).
- Upstreamable: the label fix.

### Columns have boxes, `display: contents` keeps the scroll position

- What: `layout/table.rs`, `layout/construct.rs`, `layout/damage.rs`, `node/node.rs`.
- `<col>` and `<colgroup>` have the box of their columns, a `<col>` width counts in
  the automatic table layout, and an element made `display: contents` and back is
  scrolled as before. A `br` with children and a `select` made a table row forget
  and keep their boxes as a whole layout would (verify mode).
- Still different in verify mode: seeds wide 1185 and first 2304 of `box_lists`.
- Upstreamable: the column boxes and widths.

### 72. The glyphs of a run are counted before they are recorded

- What: `blitz-paint` `text.rs` (`draw_glyph_run`).
- A recording collects them into a list, which grew step by step.
- Upstreamable: yes.

### What Lit and Shoelace needed

- What: `shadow.rs` (`set_adopted_styles`), `layout/inline/layout.rs`.
- Constructed style sheets adopted by a shadow root or the document. A percentage
  width of an inline-block or inline-flex box counts as auto while the box around it
  takes its width from its content, and is of that width afterwards; it filled the
  line before.
- Repro: `../krate-script/tests/it/shadow.rs`.
- Upstreamable: the percentage width.

### 73. The animations of scripts

- What: `blitz-dom` `script_animation.rs` (new), and its joins in `document.rs`
  (the store, `is_animating`), `resolve.rs` (`needs_resolve_at`, around
  `resolve_stylist`), `node/element.rs` (`script_animation`), `stylo/dom.rs`
  (`animation_rule`, `has_animations`), `stylo/traversal.rs` (the flag stays).
- `Element.animate` was kept in time by scripts and not drawn. The embedder
  gives keyframes, timing and a hold or start time; a resolve brings the
  elements whose sample changed to a block of declarations at the animation
  level of the cascade, over the animations of sheets and under `!important`
  and transitions. Keyframes are computed against the element's rules without
  animations and are computed again when those or the parent's style change.
  A sample that does not change costs no style.
- `css_animations` and `change_css_animation` show and move those of sheets.
- What becomes `display: none` ends the animations of all inside it
  (`stylo/traversal.rs`), as in browsers; they start again when it comes back.
  Test: `an_animation_starts_again_after_display_none` (`incremental.rs`).
- Repro: `../krate-script/tests/it/animations.rs`.
- Upstreamable: the drawing, with an interface of its own.

### 74. The events of CSS animations and transitions

- What: `blitz-dom` `animation_events.rs` (new), its call in `resolve.rs`;
  `stylo/traversal.rs` (a set at rest asks for no style); `stylo` `matching.rs`
  (finished animations stay) and `servo/animation.rs` (0s animations are made).
- Nothing was told to scripts, so what waits for `animationend` never went on.
  Finished animations were also dropped, which lost their fill at the next
  restyle.
- Repro: `a_finished_animation_fills_after_a_restyle` (`incremental.rs`),
  `animation_events.js` in `../krate-js-rt/tests/pages`.
- Upstreamable: the two changes of `stylo`.

### 75. Fractional text, wrapping and hidden contents

- On macOS Stylo preserves fractional CSS font sizes until `blitz-dom`
  passes hundredths of a pixel to the shaper. Parley skips letter spacing
  on inline objects and padding struts during measurement and wrapping.
  `parley_engine` adjusts the ascent of the legacy Mac families. Parley's
  text fit test allows one CSS layout unit without changing the alignment
  width. `layout/inline/layout.rs` rebreaks simple balanced paragraphs and
  scores breaks in the last four lines of simple paragraphs under pretty
  wrapping (`inline/pretty.rs`). Parley resolves preserved tabs against the
  current line. Fractional tab stops use the shaped space advance and
  the position on the line. Pretty wrapping accounts for inline boxes.
  Closing padding belongs to the preceding word for pretty wrapping and
  min-content widths. The inline strut uses the layout text when measuring
  trailing spaces. RTL lines keep trailing space on the correct side.
  Viewport units retain fractional app units in Stylo.
- Parley keeps the fractional line origin through layout. Inline flex boxes
  export their baseline in CSS layout units. Inline bounds use the metrics
  of each fragment. This also keeps the background of a span with hidden
  borders from extending into neighbouring text.
- `layout/round.rs` retains content-box offsets for text, markers and editors.
  Stylo parses inherited `-webkit-font-smoothing` and `blitz-paint` signals
  the smoothing mode to the Mac glyph cache via the run hint flag.
- Stylo exposes `content-visibility`. Construction skips descendants of a
  hidden block, flex or grid container. Restyles invalidate those boxes so
  a visible container can recover its children. Auto still lays them out.
- Reproduced by `paint_css.rs` and `chromium_css.rs` under `../krate-doc/tests/it`.

### 76. Controls and their default appearance

- Stylo exposes inherited `accent-color`. Blitz DOM sizes and aligns fields,
  selects, checkable inputs and sliders using their appearance, font metrics
  and available space. Unknown input types use text field metrics.
  `blitz-paint` draws the native frames and marks with the selected colour
  scheme, disabled state, accent and text direction. Colour inputs paint
  their swatch inside both native and author-supplied frames.
- Block fieldsets reserve space for the first in-flow legend. The disclosure
  marker contributes its advance without inflating the line. Closed details
  suppress direct text. Disabled controls account for background contrast.
  Date and time fields reserve space for the editor and picker icon.
  Automatic focus rings follow asymmetric and elliptical corners, account
  for whether a frame is present and paint both rings in each scheme.
  A resizable textarea shows a grip. Drag resizing remains unimplemented.
- Reproduced by `default_css.rs`, `text-field-size.html` and
  `control-baselines.html`. Author styles still apply with `appearance: none`.

### 77. Generated text and list numbering

- `blitz-dom` tracks generated text as elements and styles change. The
  counter walk handles nested scopes, quote depth, list values, reversed
  lists and saturated arithmetic. An HTML list type contributes its
  presentational hint. The default sheet supplies the quotation marks of
  `q` through generated content.
- Reproduced by `generated-content.html` and `generated_css.rs`, including
  insertion, removal and restyling. Locale and counter style support is partial.

### 78. Backgrounds, outlines and clipping

- `blitz-paint` calculates gradient geometry per tile and normalizes omitted,
  decreasing and out-of-range stops, repeating phases and interpolation.
  Conic centres resolve lengths and percentages in CSS pixels before
  the result is scaled to device pixels, as radial centres do.
  Background layers blend in an isolated group. A drop shadow with no
  colour uses the current text colour. The document tile painter converts
  luminance masks to coverage. It also applies an ordered dither to
  gradient ramps, anchored to the page or fixed layer. It interpolates in
  the requested colour space and dithers premultiplied RGB. The origin
  is part of the tile cache key.
- Border segments, bevel colours, outline offsets, clip radii, arcs, fill
  rules and layer bounds affect the final silhouette. Dashes and dots
  follow rounded sides and corners. Thick dots and curved
  edges still differ at some sizes. The collapsed table painter snaps the
  two sides of shared rules from the unsnapped box. Gradient border images
  use nine stretched slices with optional centre fill and outsets. Culling
  and opacity bounds include the outset. Bitmap and repeating slices are
  outside this patch.
- Reproduced by `paint_css.rs`, `chromium_css.rs` and `chromium-paint.html`.

### 79. Text decoration strokes

- `blitz-paint/src/text_decorations.rs` paints double, wavy, dashed and
  dotted decorations at device scale. Short runs, fractional widths and
  higher scales are covered by `text_paint.rs`. Stylo enables inherited
  `text-decoration-skip-ink`. The painter uses glyph outlines to interrupt
  the stroke and its shadow. Some curves and mixed runs still differ.
- Runs retain fractional top padding until the text fragment is snapped.
  Decorations snap the baseline separately from their vertical offset.
  Overlines and strikes use the run ascent on macOS.
- Stylo exposes `-webkit-text-stroke`, its colour and width longhands, and
  `paint-order`. The painter uses the run outlines and respects fill and
  stroke order. See `text_paint.rs` for regression tests and
  `chromium-text.html` for the separate Mac glyph comparison.

### 80. Projection of transformed surfaces

- `blitz-dom/src/stylo_to_kurbo.rs` composes the 3D matrix and reduces the
  flat element to a projective map. Bounds and hit testing retain the
  homogeneous divisor. The parent perspective and its origin participate
  in the projection. Keep the facing direction of the full 3D matrix
  so both drawing and hit testing respect `backface-visibility`, including
  when the projected transform is affine.
- `blitz-paint/src/render/perspective.rs` records the subtree in local
  coordinates, passes it to the document rasterizer and samples the
  premultiplied result through the inverse map. Ordinary affine transforms
  keep their original paint path. Oversized surfaces use smaller rasters
  with the same projected bounds. Depth sorting across groups is unsupported.
  See `KNOWN.md` for limits and `default_css.rs` and `projected_controls.rs`
  for tests.

### 81. Variable fonts, wrapping and table geometry

- On macOS the Parley shaper preserves fractional advance deltas for
  variable fonts without Apple tracking. The document mask cache recovers
  an integer axis value when the normalized location round-trips. Channel
  quantization precedes luminance selection for smoothed text.
- `blitz-dom` measures line breaks in mixed fonts, including padding at
  emergency breaks. Positioned table sections start after top captions and
  account for collapsed borders. The isolated row fallback in `stylo_taffy`
  preserves space between cells. See `paint_css.rs` and `chromium_css.rs`.
- Parley and `inline/pretty.rs` reserve complete 1/64 CSS pixel units
  at span boundaries when fitting a line. Glyph placement keeps the
  fractional advances. Table construction gives adjacent out-of-flow
  children an anonymous cell so their row contributes border spacing
  and collapsed edges. See `sprint_wrap_table.rs`.
- `blitz-dom` tests the next fragment when a CSS pixel overlaps a
  standalone collapsed space and a static inline on the same horizontal
  left-to-right line. It uses the shared baseline, font bounds and the
  completed spans' advances. The original cluster positions still drive
  caret placement and selection. See `sprint_wrap_table.rs`.
- `blitz-dom` rebuilds inline text when `text-wrap-mode` changes in
  `layout/damage.rs`. Parley stores the mode with the collected text.
  Reusing that text after a switch to `white-space: nowrap` kept the old
  breaks at a fixed width. The document test in `sprint_wrap_table.rs`
  changes the mode in both directions.
- On macOS, `blitz-dom/src/stylo_to_parley.rs` tries the installed
  `.ThonburiUI` after the author's families for lists starting with
  `system-ui` or `BlinkMacSystemFont`. A named Thai font anywhere in the
  list still wins. The regression in `sprint_wrap_table.rs` checks both
  orders and an Arial-led list at two scales.

### 82. Vertical and sideways flow

- The document enables the Blitz writing mode adapter. Axis conversion
  preserves viewport positioning through incremental layout. Parley
  exposes cluster advances for upright text. The painter uses Unicode
  vertical orientation to distinguish upright and sideways glyphs.
- `blitz-dom/src/node/columns.rs` maps text, pointer coordinates, selections
  and carets between Parley and each physical column. Break fragments use
  their newline's source offset and line metrics. See `vertical_columns.rs`
  for pointer selection and break positions at the ends of columns.
- See `generated_css.rs` for logical sizes, column directions and a live
  change of text orientation. Rotated masks and mixed scripts can differ.

## winit

`winit` 0.30.13, https://github.com/rust-windowing/winit, commit
e9809ef54b18499bb4f2cac945719ecc2a61061b, Apache-2.0 (`winit/LICENSE`), without
its examples and tests. Used by `../krate-soft`.

### W1. The input method is opened late

- What: `platform_impl/linux/x11/ime/mod.rs` (`Ime::later`, `open`), `mod.rs`,
  `ime/callbacks.rs` (visibility).
- The event loop starts without an input method, and the first call of
  `Window::set_ime_allowed`, with either answer, opens it and gives every window
  its context, by the code that replaces a method that ended. `krate-soft` calls
  it when a text field gets the focus.
- Why: opening one took 12 to 14 ms of a start of 81, most of it to read the
  compose table of the locale. Dead keys come from xkbcommon and work without.
- Upstreamable: as an option.

### W2. A wheel turned by a program counts once

- What: `platform_impl/linux/x11/event_processor.rs` (`has_scroll_axis`).
- XTest, which remote desktops and test tools use, presses and releases button
  4 or 5 for a step of the wheel. Both were reported as one, so that each step
  scrolled twice. The release is left out, and so is the press when the device
  tells the motion of a scroll axis.
- Test: `points_and_types` (`../krate-soft/tests/it/x11.rs`).
- Upstreamable: yes.

### W3. A key the input method took

- What: `platform_impl/linux/x11/event_processor.rs` (`taken_key`,
  `tell_taken_key`).
- A press that an input method keeps for itself was never told. It is now a press
  of the key `Process`, as browsers name it, before what the method made of it. A
  method can also hand a key back, which is told as before, so the press waits until
  something is composed or the key is up. A dead key that waits for the next one is
  told as such, which the compose table inside Xlib does not do.
- Upstreamable: perhaps.

### W4. A composition that goes on after a result

- What: `event_processor.rs` (`ImeEvent::Update`).
- Text that was composed after a commit was dropped, because the method had not
  said that it starts again. Hangul enters a syllable with the first letter of the
  next, so that only every other one was shown while it was typed.
- Checked with fcitx5 and its Hangul engine.
- Upstreamable: yes.

### Style properties keep their place

- What: `blitz-dom` `node/element.rs` (`set_style_property`): `prepare_for_update` and
  `update` of the declaration block instead of `extend`.
- A property that was set again moved to the end of the `style` attribute, unlike in browsers.
- Upstreamable: as it is.

## accesskit_atspi_common

`accesskit_atspi_common` 0.21.2, MIT OR Apache-2.0, without its lock file and
changelog. Used by `accesskit_unix` in `../krate-soft`.

### A1. What AT-SPI was not told

- What: `node.rs` (`state`, `aria_attributes`, `xml_role`, `relation_set`).
- The states expandable, expanded, has-popup and invalid; the object attributes of
  Core-AAM (level, xml-roles, current, live, atomic, haspopup, invalid, sort,
  autocomplete, places in a table, roledescription, keyshortcuts, valuetext); and the
  relations labelled-by, described-by, details, flows-to and error-message. AccessKit
  has the data and left them out.
- Why: Orca reads the level of a heading, the kind of a landmark and whether a menu
  is open from these.
- Repro: `../krate-soft/tests/it/speech.rs`.
- Upstreamable: yes, all of it.

### A2. The name of the app

- What: `context.rs` (`set_app_name`).
- Every app has the same executable, whose name the bus was given.
- Upstreamable: as an argument.

## parley, parley_engine

0.13.0, https://github.com/linebender/parley, Apache-2.0 OR MIT (licence files in
each directory), the published contents without `README.md`. Vendored for the
memory of text layouts: a page keeps one for each of its paragraphs.

### Text metrics at display scale

The builder passes its device scale through the style and fallback run
metrics. In `layout/style_metrics.rs`, `layout/data.rs`, `layout/line_break.rs`
and `style/mod.rs`, quantized ascent, descent and normal line height use
CSS pixels. The half-leading above a baseline is floored on that same
grid. The layout still stores positions in device units. See the native
document test `tests/display_scale.rs` and the `--scale` option in boxdiff.

### P1. Characters and clusters are smaller

- What: `parley_engine` `shape/data.rs`, `shape/shaped_text.rs`, `shape/atom.rs`;
  `parley` `layout/data.rs`, `layout/line_break.rs`.
- A `Character` takes 8 bytes and not 12, a `ShapedCluster` 16 and not 24: the
  start of a grapheme is a flag, the style of a cluster is that of its first
  character, and its length is in bits the flags had left. More than 16,383
  characters in one cluster are several clusters, all but the first without
  glyphs.
- Test: `a_cluster_of_very_many_marks_keeps_its_text` in `memory.rs` of
  `../krate-doc/tests/it`.
- Upstreamable: yes, in part.

### P2. Layouts have no spare room

- What: `parley` `builder.rs` (`build_into_layout`), `context.rs`,
  `layout/data.rs` (`settle_into`), `layout/line_break.rs`; `parley_engine`
  `shape/shaped_text.rs` (`settle`).
- A layout is built in one of the context and then moved into lists of the size
  it needs. Before, a glyph was reserved for each character, and runs, items and
  lines had room for four.
- Test: `text_layouts_keep_no_spare_room` in `memory.rs` of `../krate-doc/tests/it`.
- Upstreamable: yes.

### P4. Texts nobody reads are packed

- What: `parley_engine` `shape/packed.rs` (new), `shape/shaped_text.rs`; `parley`
  `layout/layout.rs` (`pack`); `blitz-dom` `document.rs` (`pack_texts`).
- Characters and clusters take 24 bytes a character. Packed they take 2 and a
  table of glyphs and flags. The first who reads them unpacks them, whoever that
  is. Texts with ligatures or marks stay as they are.
- Test: `packed_texts_come_back` in `memory.rs` of `../krate-doc/tests/it`.
- Upstreamable: no.

### P3. Content widths are calculated once

- What: `parley` `layout/layout.rs` (`content_widths`, `min_width`), `layout/data.rs`;
  `blitz-dom` `resolve.rs` (`Shaper::shape`), `layout/inline/layout.rs`,
  `layout/inline/strut.rs`.
- Each layout of a paragraph calculated them at least once, on one thread. They
  are kept until an inline box gets another width or the indent changes. Those of
  text without boxes are calculated by the threads that shape it.
- Test: `content_widths_follow_what_changes` in `memory.rs` of `../krate-doc/tests/it`.
- Upstreamable: yes.

### P5. The state of the line breaker is not copied for each line

- What: `parley` `layout/line_break.rs` (`BreakLines::revert`, `Contributed`).
- `revert` is gone: it kept a copy of the state for each line, and nobody called
  it. The styles of a line are in a list without an allocation of its own.
- Upstreamable: the second part.

### P6. The families of a `font-family` list are looked up once

- What: `parley` `font.rs` (`Fonts`), `resolve/mod.rs` (`resolve_font_family`);
  `FontContext::collection` is a `Fonts`, which `blitz-dom` makes from a
  `Collection` and asks through `to_ask`.
- Each text looked every name of its list up, which makes a copy of the name in
  lower case: 8% of shaping the texts of a long page. Changing the collection
  forgets what is known.
- Test: `a_font_that_comes_later_is_used` in `fonts.rs` of `../krate-doc/tests/it`.
- Upstreamable: yes.

### P7. A dropped node asks no empty tables

- What: `blitz-dom` `document.rs` (`clear_interaction_state_for_removed_node`) and
  `scrolling.rs` (`reset_node_scroll_state`) ask `scrollbar_activity` and
  `hidden_scrolls` only when something is in them.
- Each question hashes the id, also of an empty table: three times for a node, a
  fifth of what clearing up after a list that a filter changed cost.
- Upstreamable: yes.
