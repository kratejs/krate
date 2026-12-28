# scriptdiff

Differential tests of page logic: the same page and the same steps in
headless Chromium (scripts on) and in the native document with its script
engine (`krate-headless`, crates/krate-script), compared after every step.
Needs Playwright with its Chromium, as `tools/boxdiff` does, whose page
server, Chromium launch options, box collection and box comparison it uses.

```sh
BIN=$CARGO_TARGET_DIR/release/krate-headless     # cargo build --release -p krate-script
node run.mjs --bin $BIN --examples <dist of examples> --web <dist of the docs site> \
    --fonts fonts.txt --out out [--only substring]
node report.mjs out/results.json > report.md
node surface.mjs --bin $BIN --examples <dist> --repo <repo root> --out ../../crates/krate-script/SURFACE.md
```

- `--engine native-logic --logic-lib <libkrate_app_logic.so>` with `--bin
  <krate-logic-headless>`: the native document driven by the app's compiled
  logic, with no script engine in the process. Only scenarios whose page
  the site's `_krate/native-logic.json` puts in the native tier run. The
  runner answers the snapshot, the point of an element, scrolling and
  history natively; an `eval` step other than a reload or the storage dump
  fails. `fixtures/logic` (`--logic <dist>`, `scenarios/30-logic.mjs`) is an
  app whose pages are all compiled.
- `run.mjs`: runs the scenarios of `scenarios/*.mjs`. A scenario is a site,
  a page and steps: `idle`, `click SEL`, `link SEL` (a click that
  navigates), `hover SEL`, `type [SEL] TEXT`, `key NAME`, `scroll X Y`,
  `wheel DX DY`, `resize W H`, `select SEL VALUE`, `eval EXPR` (the values
  are compared too), `back`, `forward`. `--probe EXPR --site S --page P
  [--steps JSON]` prints the value of an expression in both engines, for
  debugging.
- `snapshot.js`: what is compared, evaluated in the page by both engines:
  the serialized document, the value and checked state of form controls,
  the focused element, the title, the location and the scroll offset. The
  runner adds console errors and the box of every element.
- `deterministic.js`: evaluated before the page's scripts in both engines:
  `Math.random`, `crypto.getRandomValues` and `crypto.randomUUID` from one
  seeded generator.
- `report.mjs`: Markdown from a run.
- `surface.mjs`, `surface-notes.json`: the table of platform members the
  client code uses and what the native engine has for each.

## What makes the two runs comparable

- Time is virtual in both. Chromium runs under Playwright's clock, installed
  before navigation and paused; the native engine under its own
  (`--virtual-time`). After a step both let the same number of milliseconds
  pass in the same slices (5 x 200 ms after a load or a navigation, 3 x 100
  ms after any other step); Chromium is given real time between slices
  until no request is pending, because its network is real.
- A timer set from a timer callback with no delay is due one millisecond
  later under both clocks (the rule of Playwright's fake clock, which the
  native virtual clock follows).
- CSS animations and transitions run on neither clock. Both engines are
  compared at their end state (`Animation.finish()` in Chromium, `settle`
  natively), as the static comparison does.
- Pointer steps act on the centre of the element as each engine lays it
  out, after the same `scrollIntoView({ block: 'center' })` when it is not
  in view.
- Chromium's context is granted the clipboard, has the UTC time zone and
  the `en-US` locale; the native process runs with `TZ=UTC`.

## When a step passes

- The serialized DOM, the form control states, the focus, the title and
  the location are equal, and the scroll offsets within 2px.
- The console errors are equal after normalization: first line, origin
  replaced, the `Uncaught` prefix removed, sorted.
- The share of elements whose box agrees within 1px is not lower than in
  the static comparison of the same page (scripts off in both engines) by
  more than half a percentage point.

## What is normalized, and why

- Attributes are sorted by name: their order is not observable to the code
  under test and differs between the parsers for duplicate handling only.
- The origin (`http://127.0.0.1:PORT` in Chromium, `https://app.localhost`
  natively) is replaced in attribute values and console messages.
- `<script type="speculationrules">` is left out, and not counted when
  elements are numbered: Chromium supports Speculation Rules, the native
  engine says it does not (`HTMLScriptElement.supports`), so the runtime
  inserts the rules in Chromium only and uses its own prefetch natively.
- The content of `noscript` is left out: the native parser reads the main
  document with scripting off, so it holds elements there and text in a
  browser.
- `history.length` is not compared: Playwright's page starts with an
  `about:blank` entry.

Nothing else is normalized. In particular inline styles are compared as
text, which is why the engine serializes them the way Blink does.
