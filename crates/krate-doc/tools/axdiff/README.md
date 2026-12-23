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
