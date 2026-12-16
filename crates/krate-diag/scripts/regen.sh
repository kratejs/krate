#!/usr/bin/env bash
# Regenerates src/codes_table.rs and tests/fixtures/*.json from the Go code in
# packages/compiler/internal/{diag,escape}. Temporary dump tests are copied into
# the Go packages and removed again. Run from anywhere.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$(dirname "$here")"
comp="$(cd "$crate/../../packages/compiler" && pwd)"
out="$(mktemp -d "${TMPDIR:-$HOME/wt}/krate-diag-regen.XXXXXX")"
source "$here/../../regen-helper.sh"
cleanup() { remove_dump_tests; rm -rf "$out"; }
trap cleanup EXIT
install_dump_test "$here/zz_dump_diag_test.go.txt" "$comp/internal/diag/zz_dump_test.go"
install_dump_test "$here/zz_dump_escape_test.go.txt" "$comp/internal/escape/zz_dump_test.go"
(cd "$comp" && KRATE_DUMP_DIR="$out" GOTOOLCHAIN="${GOTOOLCHAIN:-go1.26.1}" \
  go test ./internal/diag ./internal/escape -run ZZDump -count=1)
mkdir -p "$crate/tests/fixtures"
cp "$out/codes_table.rs" "$crate/src/codes_table.rs"
cp "$out/diag_registry.json" "$out/diag_format.json" "$out/escape_cases.json" "$crate/tests/fixtures/"
rustfmt --edition 2024 "$crate/src/codes_table.rs"
