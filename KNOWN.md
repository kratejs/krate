# Krate Native without a webview: known gaps and what is left

State of 2026-12-24. The renderer is chosen with `native.renderer: "native"`.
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

- Pages that use `eval` or `new Function` run on the script engine (`qs`).
- `Intl` is missing outside of the document parts (`luxon`).
- Date rendering adds a long zone name for explicit UTC settings. Other
  local zone names still vary by host.
- On Apple silicon all 500 random programs (seeds 1 to 500) matched Node 26.
  The library drivers matched 31 of 34. Differences remain in curves,
  luxon and qs. These drivers are separate from the UI pages below.
- `CSSStyleSheet`, `adoptedStyleSheets`, `attachShadow` and custom elements are
  only on the engine; a page that uses them runs there.
- Some properties differ in detail; `crates/krate-native-logic/src/lacks.txt`
  lists them (`engine`, `lacks`, `refuses`).
- On Apple silicon 4,219 of 4,817 selected strict-script test262 tests
  passed compiled and 4,665 passed on QuickJS. See `entries.md`.
- On macOS with `--mac-shortcuts`, both engines matched 240 of 252 recorded
  editing scenarios. No probes timed out. Differences remain in date
  controls, dragging, rich text, selection geometry and undo key events.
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
