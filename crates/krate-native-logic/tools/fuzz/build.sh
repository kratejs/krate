#!/bin/sh
# build.sh <programs dir> <gen dir> [per crate]: compiles the programs and runs
# them into <gen dir>/out.txt. From anywhere in the repository; builds into
# $CARGO_TARGET_DIR (or target) and $CARGO_TARGET_DIR/apps/<name of gen dir>:
# two generated workspaces must not share a directory.
set -e
export TZ=UTC
programs=$(realpath "$1"); mkdir -p "$2"; gen=$(realpath "$2"); per=${3:-25}
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
target=${CARGO_TARGET_DIR:-$repo/target}
apps=$target/apps/$(basename "$gen")
cd "$repo"
rm -rf "$gen/b"* "$gen/app" "$gen/prelude"
cargo run -q -p krate-native-logic --bin fuzz -- "$programs" "$gen" "$repo/crates/krate-js-rt" "$per"
[ -e "$gen/Cargo.lock" ] || cp Cargo.lock "$gen/"
cd "$gen"
CARGO_TARGET_DIR="$apps" cargo build -q --offline > build.log 2>&1 || { grep -m5 -A12 "^error" build.log; exit 1; }
node "$repo/crates/krate-native-logic/tools/fuzz/fuzz.mjs" run "$programs" "$apps/debug/fuzzrun" out.txt
# Programs that run for rounds once more, without a collection.
if ls "$programs"/l*.js >/dev/null 2>&1; then
	NOCOLLECT=1 node "$repo/crates/krate-native-logic/tools/fuzz/fuzz.mjs" run "$programs" "$apps/debug/fuzzrun" out-nocollect.txt
fi
