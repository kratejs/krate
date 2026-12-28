# Krate Native reliability loop

Use a dedicated desktop. Each launch creates a real window and macOS can
activate it. The script uses DOM events in the fixture only. It never drives
the system keyboard, mouse or clipboard.

Build the workspace packages and the release Rust CLI and native shell as
for the desktop benchmark. From the checkout root, point the runner at
those binaries and a fresh output directory outside the checkout. Python
3.12 and the standard library suffice. On Linux run under X11, or prefix
the capture command with `crates/krate-native-platform/tests/on-display.sh`
to use Xvfb with Openbox. Allow more than two hours plus build time.

```sh
python3 scripts/test_native_reliability.py
python3 scripts/native-reliability.py --bin target/release --packages packages \
  --sha "$(git rev-parse HEAD)" --out ../reliability
python3 scripts/native-reliability.py --verify ../reliability --sha "$(git rev-parse HEAD)"
```

For a short wiring check add `--cycles 3` to the capture only. This selects
one-second idle intervals and marks the result as smoke. The two-hour
verifier rejects every smoke run regardless of its length.

## What runs

The Rust CLI builds a private native CPU app by default. For GPUI, build
the Windows x64 shell with `--features gpui` and add `--window gpui` to
the capture command. Use a separate output directory for each backend.
Verification checks every launch trace against the recorded backend. The shell runs it with
`--dev` for the benchmark driver's control channel. This exercises the
native renderer, QuickJS, routing and the TypeScript file host. It does
not exercise OS input delivery, signed installation or a distributed
app's startup policy. Record the actual machine and display environment
when attaching a result. A hosted desktop cannot certify physical hardware.

Each process must read the previous UTF-8 note into the editor before
changing it. The runner saves a unique, fixed-length revision and checks
both the host readback and raw file. Each of ten round trips opens the
review route, verifies its saved value, returns to the editor and verifies
the text again. A 12-second idle period in that same state precedes each
memory snapshot. The shell must acknowledge quit, exit zero, leave the
same bytes on disk and have no observed surviving descendants. One extra
process reopens the final save. Its runtime and build time do not count
toward the required 7,200 seconds from first open to last editing close.

Windows uses process working sets and parent IDs from CIM. Unix uses RSS,
parent IDs and a private process group. Both retain observed child IDs
through the post-exit snapshot. A detached process that loses all ancestry
before any sample may escape detection. These are summed resident bytes,
which can include shared pages. The host used here normally runs in the
shell process.

## Evidence and investigation

Retain the whole directory even on failure. `events.jsonl` is flushed and
synced with each event. It includes monotonic and UTC timestamps, binary
and asset hashes, machine details, saved and reopened text, idle memory
by PID, counts and shutdown results. Each launch also has a numbered
stderr file. A failed cycle stops the run. Inspect the last event, the
corresponding stderr, and any crash reports. An interrupted log, gaps
over 120 seconds, inconsistent clocks, missing samples, fewer than 30
full cycles or a failed final read cannot pass verification.

The verifier recomputes `summary.json` from the events and checks the
stderr hashes and renderer traces. It screens for sustained increases
across launches using each cycle's median idle bytes, and within a
launch using the median at each of the ten positions across all cycles.
For both series the last two quarter medians must each exceed the first
quarter median by more than three first-quarter median absolute deviations
to flag growth. Within a launch the excess must also exceed 1% of that
baseline. This is a proposed investigation threshold. Review raw values
and the reported medians even if the screen passes. Growth below this
threshold and leaks in longer uninterrupted sessions can go undetected.
