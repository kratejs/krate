package build

import (
	"strings"
	"testing"
)

// JSX passed in a prop to a component that also takes component children
// renders in place when it holds only markup and components: no client slot,
// props registration or script, also beside a control with unset handler props
// and under a guard on the prop.
func TestInertJSXPropWithComponentChildrenStaysStatic(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"icons/x.svg": `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 6l12 12"/></svg>`,
		"src/components/input.tsx": `export function Input(props: { id: string; label?: string; onInput?: (e: Event) => void }) {
  var control = <input id={props.id} onInput={props.onInput} />;
  if (!props.label) return control;
  return <div class="field"><label for={props.id}>{props.label}</label>{control}</div>;
}`,
		"src/pages/index.tsx": `import { Input } from '../components/input';
function FolderIcon() { return <svg viewBox="0 0 24 24"><path d="M5 5h14v14H5z" /></svg>; }
function Button(props: { children?: any; type?: string; onClick?: (e: MouseEvent) => void }) {
  return <button class="btn" type={props.type || "button"} onClick={props.onClick}>{props.children}</button>;
}
function Item(props: { icon?: any; children?: any }) {
  return <li><span class="icon">{props.icon}</span><ul>{props.children}</ul></li>;
}
function Section(props: { footer?: any; children?: any }) {
  return <section><div>{props.children}</div>{props.footer ? <div class="actions">{props.footer}</div> : null}</section>;
}
function Leaf() { return <li>a.ts</li>; }
export default function P() {
  return <main>
    <ul><Item icon={<FolderIcon />}><Leaf /></Item><Item icon={<Icon name="x" />}><Leaf /></Item></ul>
    <Section footer={<b>Save</b>}><Input id="a" label="A" /></Section>
    <Section footer={<Button type="submit">Send</Button>}><Input id="b" label="B" /></Section>
  </main>;
}`,
	})
	if js != "" || strings.Contains(html, "<script") || strings.Contains(html, "<template") {
		t.Fatalf("page must ship no script:\nHTML:\n%s\nJS:\n%s", html, js)
	}
	for _, want := range []string{
		`<span class="icon"><svg viewBox="0 0 24 24"><path d="M5 5h14v14H5z"></path></svg></span>`,
		`M6 6l12 12`,
		`<div class="actions"><b>Save</b></div>`,
		`<div class="actions"><button class="btn" type="submit">Send</button></div>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
}
