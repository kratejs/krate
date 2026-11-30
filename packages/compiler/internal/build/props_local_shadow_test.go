package build

import (
	"strings"
	"testing"
)

// TestOmittedPropDoesNotReadSameNamedLocal checks that `props.x` for a prop
// the caller left out is undefined, even when the component declares a local
// named x.
func TestOmittedPropDoesNotReadSameNamedLocal(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
function Shadow(props: { area?: boolean; className?: string }) {
  var area = "M0 0";
  var className = "a " + (props.className || "");
  return <p data-area={props.area ? "yes" : "no"} class={className}>{area}</p>;
}
function Live(props: { area?: boolean; className?: string }) {
  const [n, setN] = createSignal(0);
  var area = "M0 0";
  var className = "b " + (props.className || "");
  return <button data-area={props.area ? "yes" : "no"} class={className} onClick={() => setN(n() + 1)}>{area}{n()}</button>;
}
export default function Page() {
  return <main><Shadow /><Shadow className="x" area /><Live /></main>;
}`,
	})
	for _, want := range []string{
		`<p data-area="no" class="a ">M0 0</p>`,
		`<p data-area="yes" class="a x">M0 0</p>`,
		`data-area="no"`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in:\n%s", want, html)
		}
	}
	if strings.Contains(html, `class="b b `) {
		t.Errorf("stateful component read its local as props.className:\n%s", html)
	}
}
