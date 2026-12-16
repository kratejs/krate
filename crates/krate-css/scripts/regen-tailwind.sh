#!/usr/bin/env bash
# Regenerates the Go goldens of the Tailwind port:
#   tests/fixtures/tailwind/golden.json   every class of the Go testdata, the
#     handwritten cases and the repository sources, run through the Go
#     generator, scanner, directives, @apply and config loaders;
#   tests/fixtures/tailwind/projects/<name>.json   the build's Tailwind
#     sequence on examples/ and packages/web.
#
# Optional: KRATE_TW_PROJECT=<dir> KRATE_TW_PROJECT_OUT=<file> dumps the
# build sequence of another project to file (for out-of-tree comparisons
# through the tailwind_project test), without touching the fixtures.
# KRATE_TW_FORCE=1 turns Tailwind on for a project that does not use it.
# KRATE_TW_CORPUS=<file> KRATE_TW_CORPUS_OUT=<file> generates every class of
# file (one per line) and writes the outputs (for the corpus test).
#
# The temporary dump tests are copied into packages/compiler and always
# removed again. Run from anywhere.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$(dirname "$here")"
repo="$(cd "$crate/../.." && pwd)"
comp="$repo/packages/compiler"
fix="$crate/tests/fixtures/tailwind"
zz="$comp/internal/css/zz_tailwind_dump_test.go"
zzb="$comp/internal/build/zz_tailwind_project_test.go"
work="$(mktemp -d "${TMPDIR:-$HOME/wt}/krate-tw-regen.XXXXXX")"
source "$here/../../regen-helper.sh"
cleanup() { remove_dump_tests; rm -rf "$work"; }
trap cleanup EXIT
install_dump_test "$here/tailwind_zz_dump_test.go.txt" "$zz"
install_dump_test "$here/tailwind_zz_project_test.go.txt" "$zzb"
export GOTOOLCHAIN="${GOTOOLCHAIN:-go1.26.1}"

project() {
  KRATE_ZZ_TWP_ROOT="$1" KRATE_ZZ_TWP_OUT="$2" KRATE_ZZ_TWP_BASE="$repo" KRATE_ZZ_TWP_FORCE="${KRATE_TW_FORCE:-}" \
    go test ./internal/build -run 'TestZZTailwindProject$' -count=1 -v | grep -E '^(ok|FAIL|---|\s+zz_)' || true
  test -s "$2"
}

cd "$comp"
if [ -n "${KRATE_TW_CORPUS:-}" ]; then
  corpus="$(cd "$(dirname "$KRATE_TW_CORPUS")" && pwd)/$(basename "$KRATE_TW_CORPUS")"
  rm -f "$KRATE_TW_CORPUS_OUT"
  KRATE_ZZ_TW_CORPUS="$corpus" KRATE_ZZ_TW_CORPUS_OUT="$KRATE_TW_CORPUS_OUT" \
    go test ./internal/css -run 'TestZZTailwindCorpus$' -count=1 -v | grep -E '^(ok|FAIL|---|\s+zz_)' || true
  test -s "$KRATE_TW_CORPUS_OUT"
  exit 0
fi
if [ -n "${KRATE_TW_PROJECT:-}" ]; then
  root="$(cd "$KRATE_TW_PROJECT" && pwd)" || exit 1
  rm -f "$KRATE_TW_PROJECT_OUT"
  project "$root" "$KRATE_TW_PROJECT_OUT"
  exit 0
fi

(cd "$repo" && git ls-files examples packages/web/src packages/components/src packages/base-docs-theme \
  | grep -E '\.(tsx|ts|jsx|js|mdx|md|html|mjs|cjs)$' | sort -u | sed "s|^|$repo/|") >"$work/src.txt"
(cd "$repo" && git ls-files --cached --others --exclude-standard -- '*.css' | sort -u | sed "s|^|$repo/|") >"$work/css.txt"
rm -f "$fix/golden.json"
KRATE_ZZ_TW_OUT="$fix/golden.json" KRATE_ZZ_TW_CASES="$fix/cases.json" KRATE_ZZ_TW_BASE="$repo" \
  KRATE_ZZ_TW_SRC="$work/src.txt" KRATE_ZZ_TW_CSS="$work/css.txt" \
  go test ./internal/css -run 'TestZZTailwindDump$' -count=1 -v | grep -E '^(ok|FAIL|---|\s+zz_)' || true
test -s "$fix/golden.json"

mkdir -p "$fix/projects"
project "$repo/examples" "$fix/projects/examples.json"
project "$repo/packages/web" "$fix/projects/web.json"
