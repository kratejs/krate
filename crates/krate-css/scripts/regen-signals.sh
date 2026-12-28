#!/usr/bin/env bash
# Regenerates tests/fixtures/signals/golden.json: Go's CSS signal analysis of
# the handwritten fixtures and of every .tsx/.jsx file under examples/src,
# packages/web/src, packages/components/src and packages/base-docs-theme that
# mentions createCSS. The temporary dump test is copied into
# packages/compiler/internal/annotator and always removed again.
#
# Usage: regen-signals.sh [out.json [roots]] (defaults: the committed golden
# and the repo corpus; roots is a colon-separated list, keys stay relative
# to KRATE_ZZ_SIGNALS_BASE, default the repo root). KRATE_ZZ_SIGNALS_ALL=1
# dumps every file under the roots, not only those mentioning createCSS.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$(dirname "$here")"
repo="$(cd "$crate/../.." && pwd)"
comp="$repo/packages/compiler"
dump="$comp/internal/annotator/zz_signals_dump_test.go"
source "$here/../../regen-helper.sh"
cleanup() { remove_dump_tests; }
trap cleanup EXIT
install_dump_test "$here/signals_zz_dump_test.go.txt" "$dump"
export GOTOOLCHAIN="${GOTOOLCHAIN:-go1.26.1}"

fixtures="$crate/tests/fixtures/signals"
out="${1:-$fixtures/golden.json}"
if [ $# -ge 2 ]; then
  roots="$2"
  fixture_roots=""
else
  roots="$repo/examples/src:$repo/packages/web/src:$repo/packages/components/src:$repo/packages/primitives/src:$repo/packages/base-docs-theme"
  fixture_roots="$fixtures"
fi
case "$out" in /*) ;; *) out="$PWD/$out" ;; esac

cd "$comp"
KRATE_ZZ_SIGNALS_OUT="$out" \
  KRATE_ZZ_SIGNALS_BASE="${KRATE_ZZ_SIGNALS_BASE:-$repo}" \
  KRATE_ZZ_SIGNALS_ROOTS="$roots" \
  KRATE_ZZ_SIGNALS_FIXTURES="$fixture_roots" \
  KRATE_ZZ_SIGNALS_PARTS="$fixtures/parts.json" \
  KRATE_ZZ_SIGNALS_ALL="${KRATE_ZZ_SIGNALS_ALL:-}" \
  go test ./internal/annotator -run 'TestZZSignalsDump$' -count=1
