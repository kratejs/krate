# Measuring the native renderer and system WebView

## Desktop capture on Windows, macOS and Linux X11

`desktop.py` builds the existing `app/` fixture in a temporary directory and
opens three short-lived windows per round for either the native renderer
(`--renderer native --window cpu|gpui`, default `native`/`cpu`) or the system
WebView (`--renderer webview --window system`). Use Python 3.9 or newer with a
logged-in desktop, or an isolated X11 display. No Python packages are needed.
Run these commands at the root of a clean checkout with dependencies installed.

```sh
pnpm build
cargo build --locked -p krate-cli -p krate-native-shell
python3 crates/krate-native-shell/tools/bench/desktop.py --bin target/debug --sha "$(git rev-parse HEAD)" --out ../native-sample.json
python3 crates/krate-native-shell/tools/bench/desktop.py --renderer webview --bin target/debug --sha "$(git rev-parse HEAD)" --out ../webview-sample.json
```

Use these last commands in PowerShell (also supporting `--window gpui` on Windows x64).

```powershell
python crates/krate-native-shell/tools/bench/desktop.py --bin target/debug --sha (git rev-parse HEAD) --out ../native-sample.json
python crates/krate-native-shell/tools/bench/desktop.py --renderer webview --bin target/debug --sha (git rev-parse HEAD) --out ../webview-sample.json
```

Use the debug build to check the harness. For an alpha run, point `--bin` at
the platform package's `bin` directory, `--packages` at the matching built
workspace `packages` directory, and `--sha` at the full source commit of
the binaries. This commit is caller-supplied. The export also records the
SHA-256 of each executable and the fixture files, version strings, effective
backend (`renderer` and `window`), OS, CPU, RAM, viewport and units. Use a
fresh output path for every run. Native runs reject a webview and WebView runs
reject `KrateNative/` user agents, failed page actions or missing paint data.
For `--renderer webview`, `desktop.py` prefers `krate-shell` in `--bin` and
falls back to `krate-shell-native` when `krate-shell` is not present.

Each round in the JSON contains the following measurements.

- `startup` launches `/work/`. For native runs (`dev=false`), first paint runs
  from spawn to the first frame with drawing commands and a positive present
  duration in `KRATE_FRAME_LOG`. For WebView runs, the driver passes `--dev`
  to read `PerformancePaintTiming` (`first-contentful-paint`, falling back to
  `first-paint` or two animation frames after load) over the stdin query channel
  without opening DevTools or injecting `page.js`, recording `paint_source`.
  Six seconds later the driver sums the shell and descendants in one process
  snapshot. Windows uses PowerShell CIM working set bytes (covering WebView2
  child processes). macOS and Linux use `ps` RSS converted from KiB to bytes;
  on macOS WebView runs also include newly started `com.apple.WebKit.*` XPC
  services (`included_xpc_pids`). Shared pages may count more than once. A
  fresh app home leaves the OS file cache intact.
- `input` opens `/work/` with `--dev` and uses `page.js` inside the process.
  Each `--times` unit runs two count clicks, two menu opens, two dialog opens
  and four single-character edits. The default is five units. Resets must
  paint before the next action. A separate burst inserts 200 characters.
  The driver checks each DOM result, then pairs the action's start with the
  next paint: for native runs, the next `KRATE_FRAME_LOG` content presentation
  that resolved layout or rasterized tiles; for WebView runs, `krateBench.inputAndPaint`
  waits for the next `requestAnimationFrame` followed by a `MessageChannel`
  post-render task (`paint_source: "raf-messagechannel"`) to measure end of
  style, layout and paint without `setTimeout` clamping.
  Both timestamps use Unix milliseconds. If a dispatch overlaps the previous
  handoff or an interval rounds to zero, the capture fails. Keep the failed
  log and repeat the full pair.
- `scroll` checks all 10,000 rows on `/list/` and runs the same
  `krateBench.scroll` as X11. The defaults are `--ms 5000 --rate 4000`
  (CSS pixels per second). It records animation callbacks, paint timestamps
  (`KRATE_FRAME_LOG` for native, post-rAF `MessageChannel` tasks for WebView)
  and intervals between paints. Use `--rounds N` to repeat all three launches.

The hosted Mac comparison also records a five-second AppKit display-link
sample after the benchmark. On a physical Mac running macOS 14 or later,
use the same probe on the main screen with the test window closed.

```sh
bench=crates/krate-native-shell/tools/bench
scratch="$(mktemp -d)"
clang -fobjc-arc -Wall -Wextra -Werror -mmacosx-version-min=14 -framework AppKit -framework QuartzCore "$bench/display-clock.m" -o "$scratch/display-clock"
"$scratch/display-clock" > "$scratch/display-clock.json"
```

The three columns in each row are callback arrival, display timestamp
and target timestamp in seconds. Inspect actual callback intervals and
the screen's nominal limits separately. Empty samples provide no timing
evidence. Keep the same scroll deadlines and acceptance limits regardless
of the reference result.

The clock stops at the renderer's buffer handoff. The driver dispatches DOM
clicks and input events directly and leaves system input alone. It excludes
OS input delivery, compositing and monitor scan-out. Compare like runs
only. The XTest/XDamage timings below use different boundaries.

Run the capture tests without a desktop with
`python3 -B crates/krate-native-shell/tools/bench/test_desktop.py`.

## Paired release measurements

Run `paired.py` once on each target with both builds on the same desktop.
Keep the app windows visible, the display scale fixed and the machine free
of other work. On Linux use an X11 desktop or a single `xvfb-run` session
for the whole command. A virtual display measures that runner only.

Prepare two checkouts with distinct version stamps. In each, build the
workspace packages and use `node scripts/build-platform-packages.mjs` with
its default profiles. Only the release CLI (`krate` or `krate-rs`), the
`shell` profile `krate-shell-native`, and built `app`, `core` and `runtime`
packages are required. Pass the appropriate platform directory and the two
source commits. Use `python` on Windows.

```sh
python3 -B crates/krate-native-shell/tools/bench/paired.py \
  --alpha-bin "$ALPHA/dist-platform/$PLATFORM/bin" --alpha-packages "$ALPHA/packages" \
  --alpha-sha "$(git -C "$ALPHA" rev-parse HEAD)" \
  --bin "$CANDIDATE/dist-platform/$PLATFORM/bin" --packages "$CANDIDATE/packages" \
  --sha "$(git -C "$CANDIDATE" rev-parse HEAD)" --out ../paired.json

# Paired WebView vs native comparison on the same build:
python3 -B crates/krate-native-shell/tools/bench/paired.py \
  --alpha-renderer webview --renderer native --window cpu \
  --alpha-bin "$CANDIDATE/dist-platform/$PLATFORM/bin" --alpha-packages "$CANDIDATE/packages" \
  --alpha-sha "$(git -C "$CANDIDATE" rev-parse HEAD)" \
  --bin "$CANDIDATE/dist-platform/$PLATFORM/bin" --packages "$CANDIDATE/packages" \
  --sha "$(git -C "$CANDIDATE" rev-parse HEAD)" --out ../webview-vs-cpu.json
```

The driver checks versions within each build, distinct commits and executable
hashes (when both sides measure the same renderer and window backend),
matching targets, app ID, page driver, expected backend traces and equal
viewports for each workload. Use `--renderer` and `--window` to benchmark both
sides on `webview` or `gpui`, or pair `--alpha-renderer` / `--alpha-window`
with `--renderer` / `--window` for alternating cross-backend comparisons on
one desktop. Commit IDs are caller-supplied. Keep build logs to establish
the profiles and source revisions. The release app is built twice from the
same fixture. Before choosing routes, the driver verifies the distributed
executable and app files against their originals. Installed bytes sum file
lengths in `dist-native/<os>-<arch>` once, excluding installer overhead, disk
allocation rounding, other shells and the duplicated staging tree.

Each side has the following samples, saved under `runs`.

- Five blocks of six fresh process launches on `/work/` alternate which build
  starts first. Startup uses the release shell without `--dev` through the
  first content handoff. Each launch gets a fresh app home. The OS file cache
  stays warm or in its existing state. One launch per block stays open for a
  six-second idle process-tree snapshot using the memory definition above.
- Each block also runs 200 individually checked inputs on a newly launched
  `/work/` page. The five blocks total 200 clicks, 200 menu opens, 200 dialog
  opens and 400 edits. Resets and the separate bursts stay outside that count.
  Input and scroll use the release shell with `--dev` and the explicit staging
  app path so the driver can query the page. The same DOM and buffer handoff
  boundaries as `desktop.py` apply.
- A five-second scroll on `/list/` targets 300 updates at 60 Hz, moving
  4,000 CSS px/s. Each `updates` entry records the zero-based deadline slot
  and actual elapsed milliseconds. Late timers skip elapsed slots. The trace
  includes stalls, skipped slots and actual handoffs through the first paint
  following the last update. Compare update and presentation rates separately.
  Window occlusion and slow timers can reduce either rate.

The summary uses nearest-rank p95 for individual inputs and intervals between
content handoffs. Proposed limits are 100 ms for inputs, 33 ms for frames
and 110% of alpha for both median startup and median idle bytes. These four
checks alone determine `pass`. Inspect skipped slots and the longest interval
as well. Use `--enforce` for a nonzero exit after saving a failing comparison.
For a short driver check, `--smoke` allows identical builds, collects one
launch, ten inputs and a one-second scroll per side, and leaves `pass` null.

```sh
python3 -B -m unittest discover -s crates/krate-native-shell/tools/bench
node --test crates/krate-native-shell/tools/bench/paced.test.mjs
```

## Paired webview and native benchmark on Linux X11

`bench.py` compares `krate-shell` (the webview) with `krate-shell-native` on
the same apps and shows where the time of the native one goes.

| File | What it does |
| --- | --- |
| `bench.py` | runs both shells in turns, one line of JSON for each run |
| `report.py` | tables of those lines: median, smallest and largest run |
| `page.js` | what is done inside a page, the same in every engine |
| `xprobe.c` | input through XTest, and when XDamage and the pixels show the answer |
| `chromium.mjs` | the work inside a page in Chromium, for reference |
| `profile.py` | samples the native shell during one operation |
| `sampler.c` | the profiler, a library to preload; needs no rights and no `perf` |
| `samples.py` | tables of the samples: parts, functions, functions of scripts |
| `frames.py` | the phases of frames, from the frame log of the engine |
| `sizes.py` | the size of a shell by crate |
| `app/` | the pages: blank, work, list, moving |

### Building

Both shells with the profile of releases and their symbols, one after the other
so that neither gets features of the other. The stripped copies are measured, the
others profiled.

```sh
export CARGO_PROFILE_SHELL_STRIP=none
cargo build --profile shell -p krate-shell
cargo build --profile shell -p krate-native-shell
strip -s -o bin/krate-shell target/shell/krate-shell
strip -s -o bin/krate-shell-native target/shell/krate-shell-native

L=/usr/lib/x86_64-linux-gnu
gcc -O2 -o bin/xprobe xprobe.c $L/libX11.so.6 $L/libXtst.so.6 $L/libXdamage.so.1
Q=$(ls -d ~/.cargo/registry/src/*/rquickjs-sys-0.15.0)/quickjs
gcc -O2 -w -shared -fPIC -fvisibility=hidden "-DQUICKJS=\"$Q/quickjs.c\"" -o prof/sampler.so sampler.c \
  $Q/libregexp.c $Q/libunicode.c $Q/dtoa.c -lm -lpthread
```

`sampler.c` reads structures of the engine: build it from the version of
`rquickjs-sys` that `Cargo.lock` has.

Build the pages with `krate native build` (`app/`, `examples/native-tasks` and
`packages/web`) and make one copy of an app directory for each page that is
measured, named `blank`, `work`, `list`, `moving`, `tasks` and `docs`. In the
`app.json` of each, `window.path` is the page, `window.title` a title no other
window has, and `appId` an id of its own.

### Running

On a display with a window manager, and nothing else on the machine:

```sh
python3 bench.py start --apps apps --bin bin --scratch tmp --out start.jsonl --rounds 9
python3 report.py start.jsonl
python3 profile.py clicks --apps apps --bin prof --scratch tmp --out clicks
python3 samples.py prof/krate-shell-native clicks-*.samples --main
python3 frames.py scroll-*.frames
```

The suites are `start`, `memory`, `work`, `input` and `scroll`. `--scale 2` runs
`scroll` with two pixels of the device for one of CSS.

### What the numbers are

- `load_ms` is the time from the start of the process to the end of the load event,
  as in `packages/native/BUDGETS.md`, and `content_ms` to the first picture on the
  display with more than one colour.
- `memory` is the whole process tree without `--dev`, 5 seconds after the window
  came and one second for the page.
- In `work`, `script` is the operation, `layout` a read of the layout and a style
  after it, and `frame` the time to a task after the next animation frame. WebKit
  rounds its clock to one millisecond.
- In `input`, a time goes from the event given to the X server to the picture
  with the changed pixels in the window. It is the same measure for every program.
- In `scroll`, `raf` is between animation frames and `shown` between pictures that
  reached the window. A picture is what is drawn within 3 ms. Dropped frames are
  counted against 60 a second.
- `KRATE_FRAME_LOG=<file>` makes the native shell write the phases of each picture.
  `KRATE_SAMPLES` is for the profiler. Without them nothing is measured.

### Investigating slow native frames on Windows

Each scroll result lists intervals over 33 ms in `over_33_ms`. The index
points to the ending frame in `paint_epoch_ms`. Native entries include
that frame's phase counters. Time between submissions also includes waits
and scheduling outside those phases.

Set `KRATE_PRESENT_TRACE=1` for a diagnostic native run. Each launch then
includes `present_trace` and `display_waits_over_16ms_us`. The latter records
long DwmFlush calls on the pacing thread. GPUI upload time includes packing
dirty tiles and inserting them into the atlas. Draw time includes finishing
the scene and submitting it. Neither measures physical scanout. Tracing
adds work, so keep diagnostic runs separate from baseline measurements.
