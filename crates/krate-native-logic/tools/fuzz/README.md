# Fuzzer of compiled scripts

Random programs, and libraries from `node_modules`, run compiled and on Node,
line by line. A difference is a wrong value, which is worse than an error.

| File | What it does |
| --- | --- |
| `gen.mjs` | the programs, seeded: header, blocks that log, three shapes |
| `libs.mjs` | libraries bundled with a driver of random inputs |
| `prelude.js` | the log and the values that say when they are touched |
| `fuzz.mjs` | writes programs, runs them on Node, compares, narrows |
| `build.sh` | compiles a directory of programs and runs them |
| `run.rs` | the runner, part of the generated workspace |

```sh
D=<scratch>
node fuzz.mjs write $D/a 1 300          # seeds 1 to 300
node fuzz.mjs write $D/a 1 100 --loop   # bodies run 200 rounds
node fuzz.mjs write $D/a 1 100 --only=methods,callbacks   # blocks of these kinds
node fuzz.mjs node $D/a                 # $D/a/node.txt
./build.sh $D/a $D/gen                  # $D/gen/out.txt
node fuzz.mjs compare $D/a $D/gen/out.txt
```

A build of a few hundred programs takes minutes, so put many in one. To narrow
what differs:

- `node fuzz.mjs narrow $D/a $D/b p00012 p00034` writes one program for each
  block of those, to build and compare in the same way.
- A `l` program prints a hash for each round. `ROUND=5 node fuzz.mjs node $D/a
  l00003` and `ROUND=5 $CARGO_TARGET_DIR/apps/gen/debug/fuzzrun l00003` print
  the lines of one round.

`libs.mjs <repository>/node_modules $D/libs` writes the libraries; the other
steps are the same. A fix belongs in `tests/js` as a case.
