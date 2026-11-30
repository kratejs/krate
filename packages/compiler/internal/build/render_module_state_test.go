package build

import (
	"strings"
	"testing"
)

// TestRenderChangingModuleStateWarns checks that a component that changes a
// module variable while it renders is reported (KR8362), and that a change
// in an event handler, or to a local of the same name, is not.
func TestRenderChangingModuleStateWarns(t *testing.T) {
	t.Parallel()
	b, _ := scProject(t, map[string]string{"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
var seq = 0;
let clicks = 0;
function Counter() { return <b data-id={"c-" + ++seq} />; }
function Shadowed() { let seq = 0; seq += 1; return <i>{seq}</i>; }
function Clicker() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => { clicks++; setN(clicks); }}>{n()}</button>;
}
export default function Page() { return <main><Counter /><Counter /><Shadowed /><Clicker /></main>; }`})
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if n := strings.Count(out, "KR8362"); n != 1 || !strings.Contains(out, "`seq`") || !strings.Contains(out, "index.tsx:4:") {
		t.Errorf("want one KR8362 warning for seq at line 4, got %d:\n%s", n, out)
	}
}
