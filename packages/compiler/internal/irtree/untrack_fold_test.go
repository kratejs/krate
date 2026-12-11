package irtree_test

import (
	"encoding/json"
	"strings"
	"testing"
)

// untrack(() => expr) folds to expr only when untrack is the runtime's: a
// function or constant of the program named untrack runs as written.
func TestUntrackFoldOnlyForRuntime(t *testing.T) {
	cases := map[string]string{
		"runtime import": `import { untrack } from "@krate/runtime";
export default function App() { return <div title={untrack(() => "folded")}>x</div>; }`,
		"unbound": `export default function App() { return <div title={untrack(() => "folded")}>x</div>; }`,
		"local function": `function untrack(fn) { return "user"; }
export default function App() { return <div title={untrack(() => "folded")}>x</div>; }`,
		"local function, prop read": `function untrack(fn) { return "user"; }
function Box(props) { return <div title={untrack(() => props.t)}>x</div>; }
export default function App() { return <Box t="folded" />; }`,
		"local const": `const untrack = (fn) => "user";
function Box(props) { const v = untrack(() => props.t); return <div title={v}>x</div>; }
export default function App() { return <Box t="folded" />; }`,
	}
	for name, src := range cases {
		tree := annotateAndBuild(t, src)
		data, err := json.Marshal(tree.Root)
		if err != nil {
			t.Fatal(err)
		}
		want := `title=\"folded\"`
		if strings.HasPrefix(name, "local") {
			want = `title=\"user\"`
		}
		if got := strings.ReplaceAll(string(data), `<`, "<"); !strings.Contains(got, want) {
			t.Errorf("%s: want %s in the static HTML:\n%s", name, want, got)
		}
	}
}
