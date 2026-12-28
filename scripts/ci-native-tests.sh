#!/usr/bin/env bash
# Compare the cases selected by libtest on this OS with the ones that passed.
# Call with a suite name, a minimum count, and cargo test ... -- [filters].
set -euo pipefail
suite=$1
minimum=$2
shift 2
mkdir -p shots
base=shots/$suite
"$@" --color never --list | tr -d '\r' | sed -n 's/: test$//p' | sort > "$base.expected"
count=$(wc -l < "$base.expected")
echo "$RUNNER_OS ($RUNNER_ARCH) $suite: $count tests selected"
if (( count < minimum )); then
  echo "Expected at least $minimum $suite tests" >&2
  exit 1
fi
"$@" --color never | tr -d '\r' | tee "$base.log"
sed -n 's/^test \(.*\) \.\.\. ok$/\1/p' "$base.log" | sort > "$base.passed"
diff -u "$base.expected" "$base.passed"
