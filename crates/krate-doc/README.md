# krate-doc

Experimental. A document for the native renderer that takes the HTML and CSS
Krate emits and produces styled boxes and pixels without a browser: styles
from Stylo (Servo's style engine), layout from Taffy and Parley, painting
through anyrender on the CPU, all by way of the Blitz crates. Scripts are
never run. Nothing here is used by a build.

It is also everything of a page that needs no window: input and its default
actions, the event dispatcher, the operations a host applies, the recorded
drawing commands and their raster in tiles. `../krate-native-renderer` puts
it into the windows of an app, `../krate-soft` shows them.

Pinned versions (exact, lock file committed): `blitz-dom`, `blitz-html`,
`blitz-traits`, `blitz-paint` 0.3.0-beta.6, `stylo` 0.24.0, `anyrender`
0.15.1, `anyrender_vello_cpu` 0.19.0. Rust 1.91 or newer. `blitz-dom`,
`blitz-paint`, `stylo_taffy` and `stylo` are built from `../vendor`
(`[patch.crates-io]`), where they carry our changes; the build of `stylo`
runs Python 3.

The tree is about 235 crates. Only the native renderer depends on it.

## Build

```sh
cargo test -p krate-doc
```

fontconfig is loaded at run time, so the build needs neither its headers nor
`pkg-config`. It does need Python 3.

## Library

```rust
let mut opts = krate_doc::Options::new("dist", "docs/intro/index.html");
opts.viewport = (1280, 800);
let mut doc = krate_doc::Doc::open(&opts)?;
doc.settle();                       // finite animations at their end state
for b in doc.boxes() { /* tag, id, classes, rect, computed values */ }
doc.render().write_png(file)?;

let button = doc.select("#save").unwrap();
doc.set_attribute(button, "class", "primary busy");
doc.resolve();                      // restyles and lays out what changed

let list = doc.select("#list").unwrap();
doc.scroll_to(list, 0.0, 120.0);    // scroll containers and sticky boxes
doc.resolve();
```

```rust
// Input: listeners first (capture, target, bubble), then the default action.
doc.add_listener(button, "click", false, |event, _doc| event.prevent_default());
doc.pointer_move(40.0, 20.0, 0);            // viewport coordinates, CSS pixels
doc.pointer_down(40.0, 20.0, Button::Main, 0);
doc.pointer_up(40.0, 20.0, Button::Main, 0);
doc.wheel(40.0, 20.0, 0.0, 120.0, false, false, 0);
doc.key_down("Tab", 0, false);              // DOM key names
doc.insert_text("text from an input method");
let effects = doc.take_effects();           // redraw, cursor, clipboard, links followed

// A host's operations, by marker.
let list = doc.find_marker(MarkerKind::Range, "c").unwrap();   // <!--k:c-->...<!--/k:c-->
doc.range_html(list, "<li>row</li>", RangeMode::Append);
doc.set_text_content(doc.find_marker(MarkerKind::Range, "6").unwrap(), "3");

// Painting for a window.
let frame = doc.record();                   // drawing commands for the viewport
let tiles = cache.page(&frame);             // tiles::TileCache: rasterizes what is new
```

- `events.rs`: the dispatcher. A `UiEvent` goes through the engine's event
  driver, which turns it into DOM events; each visits the listeners of its
  type on the path from the document node to the target and back, and its
  default action runs unless a listener prevented it. Listeners are Rust
  closures that receive the event and the engine's document; `Listeners` is
  a shared handle, so a listener may add and remove listeners. Default
  actions come from Blitz (hover, active, focus of text fields, text
  editing, checkboxes, radio buttons, labels, `details`, links, form
  submission, wheel scrolling with chaining, selection) and from `input.rs`
  (a press focuses the focusable element it lands in, Tab order by
  `tabindex`, Enter and Space activate, focus rings only for keyboard
  focus).
- `markers.rs`, `ops.rs`: the index of the compiler's markers and the
  operations by node (text, attributes, classes, inline styles, HTML before
  a node or into a marker range, removal, value, checked, focus, scrolling).
- `tiles.rs`: `Frame` (the viewport as `anyrender` commands, each with its
  device bounds and a hash that leaves its position out) and `TileCache`.
  `Doc::render` and `Doc::render_viewport` rasterize through the same tiles,
  so a pixel of the page does not depend on the scroll offset: the
  rasterizer works in 32-bit floats, and one raster of a viewport differs
  from another at a different origin by a level or two in a fraction of a
  percent of the pixels (`tests/tiles.rs`). A frame is split into layers
  where content that scrolls and boxes fixed to the viewport take turns in
  paint order (`Frame::layers`); fixed layers get tiles aligned to the
  viewport, so a scroll rasterizes only page tiles that come into view.
  The tiles a frame lacks are rasterized on several threads (the cores up
  to four, `KRATE_RENDER_THREADS`); the pixels do not depend on how many.
- `filter.rs`: the CSS filter functions on a raster. The CPU rasterizer
  draws no backdrop filter and, with its `filters` feature, one blur or
  one shadow per layer (and none with its threads on), so that feature
  stays off: a tile renders the content of a filtered layer, or what is
  under a layer with a backdrop filter, into a picture of its own with
  the filter's reach around it, filters it and draws it in the layer's
  place (`tests/filters.rs`). The backdrop is whatever the frame draws
  before the layer, also in other layers, so the key of such a tile
  follows the page under a fixed box.
- `ax/`: the accessibility tree, without anything of a system: roles (`role.rs`),
  names and descriptions (`name.rs`), states (`state.rs`), text with the place of each
  character (`text.rs`), updates (`mod.rs`) and what may be asked for (`act.rs`). The
  command `ax` of krate-headless prints it, and `tools/axdiff` compares that with
  Chromium.
- `find.rs`: find in page over the laid out text: the matches, one of them
  selected and scrolled into view (`tests/find.rs`).
- `classify.rs`: what kind of thing a drawing command is (a pixel-aligned
  rectangle, a rounded rectangle, something only the rasterizer draws), for
  a GPU painter and for `krate-doc scene`.
- `control.rs`: a line protocol that drives a document without a window.
- Resources resolve inside the site root only (`net.rs`); `data:` URLs work;
  anything else is refused and listed in `Doc::net_log`.
- `Doc::inner` and `Doc::inner_mut` give the Blitz document for everything
  the helpers do not cover (`inner_mut().mutate()` is the DOM mutation API).
- `fonts.rs`: generic families and substitute names are configurable, so the
  same font files are used as in a browser on the same machine.
- `ua.css` adds browser defaults Blitz's user-agent sheet lacks (form control
  fonts and borders, the root colour following the colour scheme).

What it does on top of Blitz, and why:

- Turns on Stylo features that are off by default and that Blitz leaves off:
  `:has()`, `:nth-child(of)`, `@scope`, `@starting-style`, container query
  parsing, `text-wrap: balance` and `text-wrap: pretty`. The switches are
  process-wide. Balancing applies to simple paragraphs of two to six lines.
  Pretty wrapping can adjust the last four lines of a simple paragraph to
  avoid leaving one short word on its own. Tabs use CSS tab stops.
- On macOS `glyphs.rs` draws ordinary grayscale text with Core Text, using
  the font bytes, variation settings and glyph indices from shaping. The
  painter respects inherited `-webkit-font-smoothing: antialiased`. Unsupported
  masks such as synthetic bold or skew fall back to the outline rasterizer.
  Set `KRATE_TEXT=off` to compare the direct rasterizer. Use the font map
  from `tools/boxdiff/fontprobe.mjs` to compare with the same system fonts.
- Applies ordered dithering to gradient colour channels, retaining the
  page origin across repaints and scrolling. Common vertical writing
  modes support upright and sideways text. Perspective uses a bounded
  intermediate surface per projected group. See [known limitations](../../KNOWN.md#static-styling-compared-with-chromium).
- Use the [strict paint check](tools/boxdiff/README.md#strict-paint-check)
  to catch even a one-channel difference on the hard-edged samples and, on
  macOS, text in several typefaces and smoothing modes.

The Blitz crates and `stylo_taffy` are vendored in `../vendor` with
changes of ours; `../vendor/PATCHES.md` lists each one. `:has()`
invalidation, which used to be a workaround here, is one of them and now
covers every way a document can change.

The gaps found against Chromium, closed and open, have reproductions in
`tools/boxdiff/repro/`; `tests/it/repro.rs` checks the closed ones.

## CLI

```sh
krate-doc layout --root dist --page index.html --viewport 1280x800 \
    --out boxes.json [--png page.png] [--scheme light|dark] [--fonts map.txt]
krate-doc pixdiff a.png b.png [--tolerance 16] [--side side-by-side.png]
krate-doc bench --root dist --page index.html     # incremental update timings
krate-doc scene --root dist --page index.html [--scroll Y]   # drawing commands by kind
krate-doc csscheck dist...                        # what the engine ignores in the CSS
```

`layout` prints parse, style, layout and paint times and the peak resident
set size. `boxes.json` has one entry per element in document order:

```json
{"tag":"div","id":"","class":["card"],"parent":3,"text":0,
 "rect":[312,174.1,656,326.2],
 "style":{"display":"block","position":"static", "...": "...",
          "font-family":"Noto Sans","font-family-list":"Inter, system-ui"}}
```

`rect` is the border box in page coordinates, without transforms. An inline
element's rectangle is the union of its line fragments at full line height.
Elements with no box (`br`, an empty inline, a table row) report zeros.

The font map (`--fonts`) has one mapping per line:

```
generic sans-serif = Liberation Sans
alias Arial = Liberation Sans
```
