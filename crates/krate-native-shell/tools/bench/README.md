# Measuring the native renderer

Compares `krate-shell` (the webview) with `krate-shell-native` on the same apps,
and shows where the time of the native one goes. Linux with X11 only.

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

## Building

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

## Running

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

## What the numbers are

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
