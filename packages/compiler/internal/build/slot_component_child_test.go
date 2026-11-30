package build

import (
	"strings"
	"testing"
)

// TestSlotPropsReachComponentChildRoot checks that a <Slot> whose child is a
// component that does not forward its props still puts the Slot's attributes
// on the child's root element in the static HTML, as the client Slot does.
func TestSlotPropsReachComponentChildRoot(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { Slot } from '@krate/runtime';
function Btn(props: { children?: any; label?: string }) {
  return <button class="btn">{props.label}{props.children}</button>;
}
function Trigger(props: { children?: any }) {
  return <Slot class="trigger" aria-describedby="tip">{props.children}</Slot>;
}
function Labelled(props: { id: string; label: string }) {
  return <div><Slot class="trigger" aria-describedby={props.id}><Btn label={props.label} /></Slot></div>;
}
export default function Page() {
  return <main>
    <Trigger><Btn>one</Btn></Trigger>
    <Labelled id="tip2" label="two" />
  </main>;
}`,
	})
	for _, want := range []string{
		`<button class="btn trigger" aria-describedby="tip">one</button>`,
		`<button class="btn trigger" aria-describedby="tip2">two</button>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in:\n%s", want, html)
		}
	}
}
