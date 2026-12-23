# Tools of the trial

How pages with compiled scripts were run and measured. Everything is built in a
directory of its own, `$TRIAL`; `compile` writes one crate for each module there
and an app crate with one of these as `main.rs` links them with `krate-doc`.

| File | What it does |
| --- | --- |
| `page.rs` | the bench page without a window, commands on standard input |
| `site.rs` | opens pages of a site with all its scripts compiled in |
| `cases.rs` | runs `../tests/js`, whose output has to be that of Node |
| `compare.py` | the bench page on `krate-headless` (QuickJS) and compiled, in turns |
| `cpuclock.c` | a clock of processor time for both, for a machine with other work on it |
| `pagecmp.py` | the HTML of pages after their scripts, compiled against QuickJS |
| `inline.py` | the scripts of each page in order, inline ones as files |
| `mounts.py`, `mounts.js` | memory after mounting and unmounting |
| `timing.py` | size and cargo time of the logic of a page as a library |
| `prof.py`, `groups.py` | where the time goes, by function and by script function |

```sh
cargo run -p krate-native-logic --bin survey -- docs=<dist>
cargo run -p krate-native-logic --bin compile -- <dist> $TRIAL/gen crates/krate-js-rt assets/<page>.js
CPU=1 python3 compare.py $TRIAL/bin/compiled-page
```

The scripts read `TRIAL`, `BENCH_DIST` (the built bench app of
`crates/krate-native-shell/tools/bench`), `BENCH_TOOLS` (that directory, for the
sampler) and `CARGO_TARGET_DIR`.
