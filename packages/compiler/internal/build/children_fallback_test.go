package build

import (
	"strings"
	"testing"
)

// `{props.children || "Copy"}` in a hydrated component renders the children
// it was given into the HTML, and the fallback when it was given none.
func TestChildrenFallbackRendersGivenChildren(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
function CopyButton(props: { children?: any }) {
  var [done, setDone] = createSignal(false);
  return <button type="button" data-done={done() ? "1" : "0"} onClick={() => setDone(true)}>{props.children || "Copy"}</button>;
}
function Glyph() { return <svg viewBox="0 0 1 1"></svg>; }
export default function P() {
  return <main><CopyButton>Copy link</CopyButton><CopyButton /><CopyButton><Glyph /> Copy code</CopyButton></main>;
}`,
	})
	for _, want := range []string{`>Copy link</button>`, `>Copy</button>`, `<svg viewBox="0 0 1 1"></svg> Copy code</button>`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
}
