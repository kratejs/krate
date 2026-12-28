# fixtures/logic

A small Krate app whose pages are in the native tier, for the `native-logic`
engine mode of the differential tests: lists (insert, remove, reorder,
update in place), conditionals, attributes, controlled fields, keys and
refs. `scenarios/30-logic.mjs` drives it.

```sh
krate native explain --build --out-dir <dist> .   # the site and the logic library
node ../../run.mjs --engine native-logic --bin <krate-logic-headless> \
    --logic-lib <libkrate_app_logic.so> --logic <dist> --out out
```
