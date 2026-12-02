package build

import (
	"strings"
	"testing"
)

// A built-in <Icon> written in a JSX prop, or in an inline array, compiles to
// SVG like one written as a child.
func TestIconInJSXPropCompiles(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"icons/check.svg": `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 12l5 5L20 7"/></svg>`,
		"icons/cross.svg": `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg>`,
		"src/pages/index.tsx": `import { createCSSChoice, createScope } from '@krate/runtime';
const TabsCtx = createScope<string>();
function Tabs(props: any) {
  const tab = createCSSChoice<string>('a', { as: 'tabs' });
  return <TabsCtx.Provider value={tab}><div class="tabs">{props.children}</div></TabsCtx.Provider>;
}
function Trigger(props: { value: string; leading?: any; children?: any }) {
  const tab = TabsCtx.use();
  return <button type="button" {...tab.trigger(props.value)}>{props.leading ? <span class="lead">{props.leading}</span> : null}{props.children}</button>;
}
function Leaf() { return <li>leaf</li>; }
function Sub(props: { icon?: any; children?: any }) {
  return <div><span class="slot">{props.icon}</span><ul>{props.children}</ul></div>;
}
function Menu(props: { items: { label: string; icon?: any }[] }) {
  return <ul class="menu">{props.items.map((it) => <li>{it.icon}{it.label}</li>)}</ul>;
}
export default function P() {
  return <main>
    <Sub icon={<Icon name="cross" />}><Leaf /></Sub>
    <Tabs><Trigger value="a" leading={<Icon name="check" />}>A</Trigger></Tabs>
    <Menu items={[{ label: "Done", icon: <Icon name="check" /> }]} />
  </main>;
}`,
	})
	for _, want := range []string{`M6 6l12 12M18 6L6 18`, `class=lead>`, `M5 12l5 5L20 7" /></svg>Done`} {
		if !strings.Contains(strings.ReplaceAll(html, `"`, ""), strings.ReplaceAll(want, `"`, "")) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
	if strings.Count(html, "M5 12l5 5L20 7") != 2 {
		t.Errorf("both check icons must compile:\n%s", html)
	}
}
