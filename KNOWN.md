# Krate Native without a webview: known gaps and what is left

State of 2026-12-25. The renderer is chosen with `native.renderer: "native"`.
What it supports is in `packages/web/src/content/docs/native/renderer.md`; this
file is the list of work.

## Before it can be the default

- [ ] Compiled page scripts are off (`native.scripts.compile`). Turn them on
      once a Windows run of the current state is clean.
- [ ] Finish the platform CI matrix after the rebase. On Apple silicon a
      native window opened, measured text, handled a scripted click and quit.
      The date picker, physical input and Windows still need live checks.
- [ ] A new Windows run: frame pacing of compiled pages, exact timers, the
      header that shook at 125 and 150 percent, animation events. Touch, pen,
      tooltips and transparent windows have not been confirmed there.
- [ ] Decide whether releases ship the shell without the webview as well.

## Compiled page scripts

- Dynamic code generation through `eval` and `new Function` still needs the script engine.
- Compiled `Intl.DateTimeFormat` covers default US numeric dates in local time or UTC.
  Other locales, formatting options and named time zones remain incomplete.
  Error stack strings do not contain JavaScript frames.
- Date rendering adds a long zone name for explicit UTC settings. Other
  local zone names still vary by host.
- On Apple silicon all 500 random programs (seeds 1 to 500) matched Node 26.
  All 34 library drivers matched, including curves, luxon and qs.
  These drivers are separate from the UI pages below.
- `CSSStyleSheet`, `adoptedStyleSheets`, `attachShadow` and custom elements are
  only on the engine; a page that uses them runs there.
- Some properties differ in detail; `crates/krate-native-logic/src/lacks.txt`
  lists them (`engine`, `lacks`, `refuses`).
- On Apple silicon 4,747 of 4,817 selected strict-script test262 tests
  passed compiled and 4,786 passed on QuickJS. The 70 compiled failures
  remain in `crates/krate-native-logic/tools/test262/expected.tsv`.
  [Dynamic code cases](crates/krate-native-logic/tools/test262/dynamic-code.md)
  lists 22 cases affected by the restriction. The other 48 remain open.
  Three of those expect one conversion of a computed key in an update.
  Node 26 converts twice. The compiled runtime retains Node behavior because
  switching to one conversion changed the output of 52 seeded programs.
- With Mac shortcuts, US date order and Liberation Sans, both engines matched
  247 of 252 Chromium editing traces. Link drag entry, whitespace and selection
  after two editor drops, Tab focus transfer and raw undo keys still differ.
  Preserve native Mac focus traversal and Undo shortcuts. The optional
  `--mac-shortcuts` mapping affects comparison input only. Other platforms
  retain their own shortcuts. Three drag differences still need work.
  The replay driver now spaces gestures from the previous delivered press.
  With delayed target resolution the duplicate selection disappeared in
  64 QuickJS trials. The five recorded exceptions remain.
- Speed: the collection between operations costs about what it saves. A
  collector that looks at new objects only was tried and left out: better on some
  pages, worse on others.
- Speed not done: special versions of hot functions, objects that are never
  allocated, regular expressions of `semver`, and the table, which is about 5
  percent slower than before the last round.
- The first run of a script is slower than in V8 in most cases, later runs are
  faster.

## Static styling compared with Chromium

- Small differences in text coverage, fallback families and inline wrapping
  remain, especially for wrapped links, mixed fonts and scripts. One extra line
  can displace an entire page. Balancing skips explicit breaks, embedded
  boxes and shaped lines. Pretty wrapping targets one short trailing word
  in simple paragraphs. The Mac text path falls back for synthetic bold and
  skew. Test complex bidirectional text and tabs with mixed fonts.
  Font smoothing settings, variable fonts and compositing affect the result.
  Stroked glyphs use vector outlines. Their edges can differ from the
  platform text mask. A missing small-caps face is not synthesized.
- Check `tools/boxdiff/repro` in `crates/krate-doc` for subgrid, fieldsets,
  broken image alternatives, details and empty inlines. Block legends are
  covered, but flex fieldsets, floating legends and implicit summary labels
  need more work. Vertical breaks now have a fragment at the end of
  their column. Mixed CJK orientation, rotated glyphs and bidirectional
  editing still need comparison. Shared 3D scenes and depth
  sorting need a 3D painter. Skipping hidden contents does not implement
  automatic offscreen containment or intrinsic placeholders.
- Check glyphs, text decoration, date and colour controls, thick dotted and
  rounded patterned borders, clip edges, shadows and colour interpolation.
  `@counter-style`, marker shapes and language-specific quotes are incomplete.
- Check decoration gaps at descenders, wave edges and dash lengths. Gradient
  border images support stretched slices. Repeating slices and bitmap border
  images need separate support. Textarea resize grips are visual only.
  Date and time fields still depend on the platform locale.
- Dithering of gradients depends on the compositor's layer
  origin. It can differ by a channel level on large smooth areas. Complex
  sweeps, long lists of stops and very large single rasters use the
  general gradient painter. Compare both exact and thresholded counts.
- Perspective projects each group onto a flat surface. Large groups use
  reduced resolution to fit 8,192 pixels per side and 4,194,304 pixels
  per surface. Text and curved edges can blur. Groups beyond eight
  nested projections or the recording budget of 16,777,216 pixels can
  still be skipped. Krate accepts clicks on visible parts of a plane
  crossing the eye where Chromium can ignore them. The 72 spaced and
  collapsed table samples agree. Link targets can differ within one
  CSS pixel of a fragment edge.
- Run the strict checks in both colour schemes and compare real pages as
  well. They cover six hard-edged samples and twelve lines of text on macOS.
  The site measurements in `entries.md` cover static pages at 1×. Separate
  2× probes still differ on the system UI font and on two gradient tiles.

## Libraries, compared with Chromium

Both on the engine and compiled, unless it says otherwise:

- Radix: arrow keys in a radio group; a select with an initial option.
- Recharts: ticks of the axes.
- 9 of 48 test pages differed from the engine at the last count: menubar, scroll
  area and toast of Radix, Headless UI, embla, a drag and drop page, codemirror,
  a motion page and a probe of styles. The count ran on a busy machine, before
  the animation events; some may be timing.
- The original 48-page manifest is missing. Separate tests on 19 routes
  found differences in Sonner focus, focus after a DnD Kit pointer reorder
  and compiled next-themes startup. Radio keys and carousel position also
  depended on when the state was read. These tests cover different inputs.

## Animations

- A Radix dialog received animation start and end events on close in a
  macOS window on QuickJS and compiled pages. The panel disappeared and
  focus returned to its trigger. Other libraries need separate checks.
- No `ScrollTimeline`, no `pseudoElement` option of `animate`, no
  `iterationComposite`, and a CSS transition cannot be paused by a script.

## Windows and input

- `window.print` and PDF output are not supported (KR7320).
- Missing: cursors from images, the touch keyboard of Windows, Control-T on
  macOS, scrolling past the end with a spring.
- The date picker shows months as numbers where the system gives no names.
- Windows x64 has an opt-in GPUI preview. It presents CPU-rasterized pixels
  through Direct3D 11. Physical DPI changes, GPU behavior and assistive
  technology still need [verification](https://github.com/kratejs/krate/issues/183).

## Not started on purpose

- Another script engine for what is not compiled.

## Out of reach

- An app as small as one that uses the webview of the system: 29 MB against 12 MB.
- Heavy scripts that are not compiled as fast as in a webview.
