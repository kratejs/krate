# axdiff

Compares the accessibility tree of `krate_doc::ax` with that of Chromium, which the
DevTools protocol gives (`Accessibility.getFullAXTree`).

```sh
P=/path/to/node_modules/playwright/index.mjs
cp pages/tricky.html <dist>/
node chromium.mjs $P <dist> out index.html tricky.html
python3 compare.py target/debug/krate-headless <dist> out index.html tricky.html --verbose
```

`-` is only in Chromium, `+` only here, `~` is a node that both have with something else
in it. `alike` in `compare.py` first evens out what is only said in another way, such
as the text of a field, which is a node of its own in Chromium.

What stays different and why:

- A `form` without a name has no role here (HTML-AAM). Chromium tells it.
- A `label` is a node of its own here also around a checkbox. Its text is left out in
  both, because the checkbox has it as its name.
- A `tbody` is a row group here, and a table without headers is still a table.
  Chromium guesses that some tables are only layout.
- A `figure` is named by its caption (HTML-AAM), a `fieldset` that is disabled says so,
  a region with `aria-live` and without a role is told.
- The items of a closed `select` are not focusable here.
- A paragraph around controls stays a paragraph.

`compose.mjs` prints what a page hears in Chromium while an input method composes.

## Keyboard and platform checks

From the repository root, with the Rust toolchain, workspace packages and
Playwright's Chromium headless shell installed, use a fresh destination.

```sh
node crates/krate-doc/tools/axdiff/check.mjs shots/axdiff
```

The driver runs the Rust example with the script engine enabled, then uses the
same HTML and keys in Chromium. It covers editing and saving a UTF-8 note,
forward and reverse Tab between two table cells, invalid submission and repair,
and opening, traversing and escaping a modal dialog. The note reports its value
in a polite status region. Persistence is a separate installed-app check.

Each fixture directory contains both sets of PNGs, `chromium.json`,
`native.json` and `diff.json`. The latter records the expected focus, control
state, counts of outline pixels on each edge and any differences after each
key. The command fails on a mismatch, missing step or Chromium page error.
Archive the directory including `summary.json` for each OS and architecture.

The native example sends key events to the renderer's in-memory window, captures
its actual pixels and replays the window's AccessKit updates through the platform
adapter. These checks neither type on the desktop nor require a screen reader.
The registered desktop service, hardware keyboard and spoken announcements
need separate tests.

| Layer | Representation and comparison |
| --- | --- |
| Chromium and AccessKit | Compare role, name, parent, order, control focus and focusability, values, descriptions, disabled, required, invalid, read-only, modal and live-region state. A Chromium text box has a text child repeating the value. AccessKit stores static text in a Label's value. Skip the native Window, the HTML label wrapper and row-group wrappers, including the body group Chromium omits. Ignore focus flags on containers because Chromium also marks the page focused and the dialog focusable. |
| AppKit | Read NSAccessibility children of an adapter on a detached NSView. Compare AXButton and AXTextField titles, enabled state, focus, values and help text. The adapter uses a modal AXWindow for the dialog, AXCell for both header and data cells, and AXGroup with subroles for live regions. Required and invalid flags are checked in AccessKit. |
| Linux | Read the AT-SPI adapter's objects directly without a session bus. Compare Button and Entry names, enabled state, focus, text and descriptions. Also check Required, InvalidEntry and Modal states. |
| Windows | Query only the test's hidden HWND from a UI Automation client thread. Compare Button (50000) and Edit (50004) names, enabled state, focus, ValuePattern values and FullDescription. Check IsRequiredForForm on the title field. Invalid and modal flags are checked in AccessKit. |

Both renderers must match `:focus-visible` and show at least one full edge
length of the fixture's blue outline pixels in each six-pixel strip outside
the active element. This tests the focused control's location and actual paint
without requiring identical font metrics. It does not measure contrast or focus
appearance in unrelated application styles.
