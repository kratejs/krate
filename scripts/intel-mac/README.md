# Intel Mac desktop measurements

Use a private test directory outside the repository on a signed-in Intel Mac
running macOS 14 or later. Keep it unlocked and available for benchmark windows.
The launcher uses caffeinate during a run. It never changes privacy permissions.
It records observations, failures and blocked checks separately. A passing smoke
run cannot qualify a build.

## Prepare the kit

Run `python3 scripts/intel-mac/stage.py /path/to/run/kit` from the source tree.
It stages the scripts and fixtures. Supply the following inputs separately.
Keep these private, including any downloaded release artifacts.

- Put verified x64 platform and alpha extractions under `core-darwin-x64/` and
  `alpha/`. Copy the matching candidate app, core and runtime package manifests
  and dist directories under `packages/`. Put the alpha run manifest in
  `alpha-pin.json` and use `example-pin.json` as the format for `pin.json`.
  Take the four binary hashes from the independent paired build report. Never
  replace a pin with the digest of an unverified download.
- Supply x64 Node 22 at `tools/node`, standalone Python 3.12 at
  `tools/python/bin/python3.12`, Pillow and NumPy under `tools/modules`, and
  Playwright with playwright-core under `node_modules`. Install its matching
  x64 Chromium headless shell with PLAYWRIGHT_BROWSERS_PATH set to the absolute
  path of `tools/browsers`.
- Place the prepared visual corpus under `visual/` with dist, matrix, pages.txt,
  grids.txt, tiles.csv and views.csv. The full run expects 600 page views and
  249 tile definitions. The smoke run uses the first page in both themes.
  Both runs also capture the seven grids at 1× and 2×.
- Under `tools/` put x64 builds of krate-doc and the native-input example
  linked with scripts/native-example-input.m as in native-keyboard-note.mjs.
  Compile scripts/note-input.swift as keys and the Swift files here as active,
  activate and probe-window (observe.swift). Compile intel-modes.m as modes
  with AppKit and CoreGraphics, and crates/krate-native-shell/tools/bench/display-clock.m
  as clock with AppKit and QuartzCore. Both use Objective-C ARC.

## Run and reconnect

Run `./Run\ Intel\ Tests.command --smoke` inside the kit. Omit the flag for
three paired benchmarks, desktop and visual checks, memory-pressure trials
and the two-hour reliability loop. Use `--diagnose` for keyboard and focused
0/64 MiB scroll tests. The AppKit test shell exercises local events when
macOS denies key posting. The direct release check remains blocked.

For remote use, place the kit in ~/KrateTests/kit and configure a verified SSH
alias with key authentication. From the controlling Mac run

```sh
python3 scripts/intel-mac/control.py --host krate-intel --folder KrateTests --output ~/KrateResults --smoke
```

The controller opens a local progress page, polls over SSH and copies the
completed run back with rsync. A disconnected monitor can reconnect with
`--resume RUN_ID` in place of `--smoke`. Exit codes are 0 for completion,
1 for failure, 2 for a blocked check and 130 for interruption.
Inspect report.json, the raw timing samples, renders.csv and tiles.csv.
A measured row records differences without declaring parity.
Use the [reporting guide](../../TESTING.md) to share a filtered summary on
[#173](https://github.com/kratejs/krate/issues/173). Keep the raw run private.
