package build

import (
	"strings"
	"testing"
)

// TestDuplicateJSXAttributeLastWins checks that an attribute given twice on
// one element keeps only the later value, as in React, and is reported
// (KR8359); overriding a spread is not reported.
func TestDuplicateJSXAttributeLastWins(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{"src/pages/index.tsx": `function Tip(props: { t: string }) { return <span title="a" title={props.t}>c</span>; }
export default function Page() {
  return <main><div class="a" class="b">x</div><div {...{ title: "x" }} title="y">y</div><Tip t="z" /></main>;
}`})
	b.Cfg.Minify = false
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	html := readOut(t, root+"/dist", "index.html")
	for _, want := range []string{`<div class="b">x</div>`, `<div title="y">y</div>`, `<span title="z">c</span>`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in:\n%s", want, html)
		}
	}
	if n := strings.Count(out, "KR8359"); n != 2 {
		t.Errorf("want two KR8359 warnings, got %d:\n%s", n, out)
	}
}
