#!/usr/bin/env bash
# Regenerates tests/fixtures/rename/golden.json from Go's renameShadowed
# (internal/parser/tsrename.go). The temporary dump test is copied into
# packages/compiler/internal/parser and removed again. Run from anywhere.
# With KRATE_ZZ_RENAME_ROOTS and KRATE_ZZ_RENAME_OUT set, dumps those roots
# instead (used for apps outside the checkout).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$(dirname "$here")"
repo="$(cd "$crate/../.." && pwd)"
comp="$repo/packages/compiler"
file="$comp/internal/parser/zz_dump_rename_test.go"
source "$here/../../regen-helper.sh"
cleanup() { remove_dump_tests; }
trap cleanup EXIT
install_dump_test "$here/zz_dump_rename_test.go.txt" "$file"
export GOTOOLCHAIN="${GOTOOLCHAIN:-go1.26.1}"

fx="$crate/tests/fixtures/rename"
export KRATE_ZZ_RENAME_BASE="${KRATE_ZZ_RENAME_BASE:-$repo}"
export KRATE_ZZ_RENAME_ROOTS="${KRATE_ZZ_RENAME_ROOTS:-$fx:$repo/examples/src:$repo/packages/web/src:$repo/packages/components/src:$repo/packages/primitives/src:$repo/packages/base-docs-theme:$repo/crates/krate-css/tests/fixtures/signals}"
export KRATE_ZZ_RENAME_OUT="${KRATE_ZZ_RENAME_OUT:-$fx/golden.json}"
cd "$comp"
go test ./internal/parser -run 'TestZZRenameDump$' -count=1
