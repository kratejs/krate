# Krate Native without a webview: known gaps and what is left

State of 2026-12-24. The renderer is chosen with `native.renderer: "native"`.
What it supports is in `packages/web/src/content/docs/native/renderer.md`; this
file is the list of work.

## Before it can be the default

- [ ] Compiled page scripts are off (`native.scripts.compile`). Turn them on
      once a Windows run of the current state is clean.
- [ ] The full test suites have to run once on the state after the rebase onto
      `rust`. During the work only the tests of changed crates ran.
- [ ] CI on Windows and macOS. The macOS windows and the date picker of macOS
      (`crates/krate-soft/src/mac/date.rs`) are type checked and have never run.
- [ ] A new Windows run: frame pacing of compiled pages, exact timers, the
      header that shook at 125 and 150 percent, animation events. Touch, pen,
      tooltips and transparent windows have not been confirmed there.
- [ ] Decide whether releases ship the shell without the webview as well.

## Compiled page scripts

- Pages that use `eval` or `new Function` run on the script engine (`qs`).
- `unescape` is missing (`uuid`), and so is `Intl` outside of the document parts
  (`luxon`).
- The text of a `Date` has no name of the time zone in brackets (`date-fns`).
- `yup`: a date given as the number 0 becomes an invalid date. `fflate` differs
  as well, and it is not known whether that is the test.
- Two batches of random programs in a row were clean before the last speed
  changes (loops for callbacks, direct calls of methods). After these, 190
  programs ran with no wrong value but the number of calls of a sort, which
  JavaScript leaves open. A batch of 500 on the merged state has not run
  (`crates/krate-native-logic/tools/fuzz`).
- `CSSStyleSheet`, `adoptedStyleSheets`, `attachShadow` and custom elements are
  only on the engine; a page that uses them runs there.
- Some properties differ in detail; `crates/krate-native-logic/src/lacks.txt`
  lists them (`engine`, `lacks`, `refuses`).
- test262: 4,047 of 4,817 chosen tests passed at the last count, against 4,631
  on QuickJS.
- Editing of text: 227 of 252 scenarios passed at the last count, against 240 on
  the engine.
- Speed: the collection between operations costs about what it saves. A
  collector that looks at new objects only was tried and left out: better on some
  pages, worse on others.
- Speed not done: special versions of hot functions, objects that are never
  allocated, regular expressions of `semver`, and the table, which is about 5
  percent slower than before the last round.
- The first run of a script is slower than in V8 in most cases, later runs are
  faster.

## Libraries, compared with Chromium

Both on the engine and compiled, unless it says otherwise:

- Radix: arrow keys in a radio group; a select with an initial option.
- Recharts: ticks of the axes.
- 9 of 48 test pages differed from the engine at the last count: menubar, scroll
  area and toast of Radix, Headless UI, embla, a drag and drop page, codemirror,
  a motion page and a probe of styles. The count ran on a busy machine, before
  the animation events; some may be timing.
- Tooltip after a click, focus return of Sonner, content of the Vaul drawer:
  to be looked at again with the animation events, which came last.

## Animations

- Animation and transition events are new. No dialog of a library with a closing
  animation has been tried with them yet.
- No `ScrollTimeline`, no `pseudoElement` option of `animate`, no
  `iterationComposite`, and a CSS transition cannot be paused by a script.

## Windows and input

- `window.print` and PDF output are not supported (KR7320).
- Missing: cursors from images, the touch keyboard of Windows, Control-T on
  macOS, scrolling past the end with a spring.
- The date picker shows months as numbers where the system gives no names.

## Not started on purpose

- A window drawn by GPUI. Windows are drawn on the CPU; both sit behind the same
  interface (`krate-native-renderer/src/window.rs`).
- Another script engine for what is not compiled.

## Out of reach

- An app as small as one that uses the webview of the system: 29 MB against 12 MB.
- Heavy scripts that are not compiled as fast as in a webview.
