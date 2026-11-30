package build

import (
	"strings"
	"testing"
)

// TestSingleTextChildIsString checks that a component given one text child
// receives it as a string at build time, as in React, whether it is rendered
// from the page or from another build-time component, and that several
// children stay an array-like value.
func TestSingleTextChildIsString(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `function T(props: { children?: any }) {
  return <p data-t={typeof props.children} data-v={typeof props.children === "string" ? props.children : "no"}>{props.children}</p>;
}
function W(props: { label: string }) { return <div><T>a &amp; b</T><T>x {props.label}</T></div>; }
export default function Page() { return <main><T>Why did my last deploy fail?</T><W label="lbl" /></main>; }`,
	})
	for _, want := range []string{
		`<p data-t="string" data-v="Why did my last deploy fail?">Why did my last deploy fail?</p>`,
		`<p data-t="string" data-v="a &amp; b">a &amp; b</p>`,
		`<p data-t="object" data-v="no">x lbl</p>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in:\n%s", want, html)
		}
	}
}
