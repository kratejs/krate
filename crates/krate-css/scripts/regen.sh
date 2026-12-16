#!/usr/bin/env bash
# Regenerates the Go goldens of the core CSS port: tests/fixtures/core/
# cases.json (handwritten inputs) and golden.json (every function run on the
# cases and on every .css file of the repository).
#
# Optional: KRATE_CSS_EXTRA_DIR=<dir> KRATE_CSS_EXTRA_OUT=<file> also dumps
# every .css file under dir (without node_modules, .krate and dist) to file,
# for an out-of-tree comparison through the extra_corpus test.
#
# The temporary dump test is copied into packages/compiler/internal/css and
# always removed again. Run from anywhere.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$(dirname "$here")"
repo="$(cd "$crate/../.." && pwd)"
comp="$repo/packages/compiler"
fix="$crate/tests/fixtures/core"
zz="$comp/internal/css/zz_dump_core_test.go"
work="$(mktemp -d "${TMPDIR:-$HOME/wt}/krate-css-regen.XXXXXX")"
source "$here/../../regen-helper.sh"
cleanup() { remove_dump_tests; rm -rf "$work"; }
trap cleanup EXIT
install_dump_test "$here/zz_dump_core_test.go.txt" "$zz"
export GOTOOLCHAIN="${GOTOOLCHAIN:-go1.26.1}"

python3 "$here/gen_core_cases.py" "$fix/cases.json"
(cd "$repo" && git ls-files --cached --others --exclude-standard -- '*.css' | sort -u | sed "s|^|$repo/|") >"$work/files.txt"

cd "$comp"
rm -f "$fix/golden.json"
KRATE_ZZ_CSS_OUT="$fix/golden.json" KRATE_ZZ_CSS_BASE="$repo" KRATE_ZZ_CSS_FILES="$work/files.txt" \
  KRATE_ZZ_CSS_CASES="$fix/cases.json" KRATE_ZZ_CSS_IMPORTS="$fix/imports" \
  go test ./internal/css -run 'TestZZCoreDump$' -count=1 -v | grep -E '^(ok|FAIL|---|\s+zz_)' || true
test -s "$fix/golden.json"

if [ -n "${KRATE_CSS_EXTRA_DIR:-}" ]; then
  extra="$(cd "$KRATE_CSS_EXTRA_DIR" && pwd)"
  find "$extra" \( -name node_modules -o -name .krate -o -name dist \) -prune -o -type f -name '*.css' -print | sort >"$work/extra.txt"
  rm -f "$KRATE_CSS_EXTRA_OUT"
  KRATE_ZZ_CSS_OUT="$KRATE_CSS_EXTRA_OUT" KRATE_ZZ_CSS_BASE="$extra" KRATE_ZZ_CSS_FILES="$work/extra.txt" \
    KRATE_ZZ_CSS_IMPORTS="$fix/imports" \
    go test ./internal/css -run 'TestZZCoreDump$' -count=1 -v | grep -E '^(ok|FAIL|---|\s+zz_)' || true
  test -s "$KRATE_CSS_EXTRA_OUT"
fi
