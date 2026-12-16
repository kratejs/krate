#!/usr/bin/env bash
# Regenerates the Go goldens of krate-frontend: tests/fixtures/resolve/
# {cases,golden}.json and tests/fixtures/graph/golden-{graph,route,walk-fixture}.json.
# Temporary dump tests are copied into packages/compiler/internal/{bundler,build}
# and removed again. Run from anywhere.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
crate="$(dirname "$here")"
repo="$(cd "$crate/../.." && pwd)"
comp="$repo/packages/compiler"
bundler_files=("$comp/internal/bundler/zz_dump_resolve_test.go" "$comp/internal/bundler/zz_dump_graph_test.go")
build_file="$comp/internal/build/zz_dump_route_test.go"
source "$here/../../regen-helper.sh"
cleanup() { remove_dump_tests; }
trap cleanup EXIT
install_dump_test "$here/zz_dump_resolve_test.go.txt" "${bundler_files[0]}"
install_dump_test "$here/zz_dump_graph_test.go.txt" "${bundler_files[1]}"
install_dump_test "$here/zz_dump_route_test.go.txt" "$build_file"
export GOTOOLCHAIN="${GOTOOLCHAIN:-go1.26.1}"

res="$crate/tests/fixtures/resolve"
graph="$crate/tests/fixtures/graph"
python3 "$here/gen_resolve_cases.py" "$res" >/dev/null

cd "$comp"
KRATE_ZZ_RESOLVE_ROOT="$res" go test ./internal/bundler -run 'TestZZResolveDump$' -count=1

# Keys are repo-relative paths; the Rust test reads the same repo files.
export KRATE_ZZ_GRAPH_BASE="$repo"
export KRATE_ZZ_GRAPH_ROOTS="$graph:$repo/examples/src:$repo/packages/web/src:$repo/packages/base-docs-theme:$repo/packages/components/src"
KRATE_ZZ_GRAPH_OUT="$graph/golden-graph.json" go test ./internal/bundler -run 'TestZZGraphDump$' -count=1
KRATE_ZZ_ROUTE_OUT="$graph/golden-route.json" go test ./internal/build -run 'TestZZRouteDump$' -count=1
KRATE_ZZ_WALK_OUT="$graph/golden-walk-fixture.json" KRATE_ZZ_WALK_PROJECT="$graph/walk" \
  KRATE_ZZ_WALK_ENTRIES="$graph/walk/entries" go test ./internal/bundler -run 'TestZZGraphWalk$' -count=1
