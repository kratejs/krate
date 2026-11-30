package build

import (
	"strings"
	"testing"
)

// A component reached through a table entry, a member tag or a variable
// renders that component at build time.

const componentRefModule = `export function Hello() { return <p>hello</p>; }
export function World() { return <p>world</p>; }
export const entries = [{ id: "a", component: Hello }, { id: "b", component: World }];
export const registry = [{ component: Hello }];
`

func TestComponentRefRendersAtBuildTime(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/components/table.tsx": componentRefModule,
		"src/pages/index.tsx": `import { entries, registry } from '../components/table';
export default function P() {
  const B = registry[0].component;
  return <main>
    <section id="member">{entries.map((b) => <b.component key={b.id} />)}</section>
    <section id="var">{registry.map((e) => { var Block = e.component; return <Block />; })}</section>
    <section id="const">{entries.map((e) => { const Block = e.component; return <Block key={e.id} />; })}</section>
    <section id="local"><B /></section>
  </main>;
}`,
	})
	for _, want := range []string{
		`<section id=member><p>hello</p><p>world</p></section>`,
		`<section id=var><p>hello</p></section>`,
		`<section id=const><p>hello</p><p>world</p></section>`,
		`<section id=local><p>hello</p></section>`,
	} {
		if !strings.Contains(strings.ReplaceAll(html, `"`, ""), want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
	if js != "" || hasHydrationScript(html) {
		t.Errorf("a page of static components needs no script:\n%s", js)
	}
}

// A tag looked up by a signal renders the component the signal starts on.
func TestComponentRefBySignalHasServerMarkup(t *testing.T) {
	t.Parallel()
	html, _ := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
function Hello() { return <p>hello</p>; }
function World() { return <p>world</p>; }
const views = { a: Hello, b: World };
export default function P() {
  const [kind, setKind] = createSignal<'a' | 'b'>('a');
  const View = views[kind()];
  return <main><View /><button onClick={() => setKind('b')}>x</button></main>;
}`,
	})
	if !strings.Contains(html, "<p>hello</p>") || strings.Contains(html, "<p>world</p><!--/k") {
		t.Errorf("the initial view is not rendered on the server:\n%s", html)
	}
}

// A component with a CSS-signal scope, reached through a registry entry,
// keeps its scope.
func TestComponentRefKeepsScope(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/components/report.tsx": `import { Tabs } from '@krate/components';
export function Report() {
  return <Tabs defaultValue="a"><Tabs.List><Tabs.Trigger value="a">A</Tabs.Trigger><Tabs.Trigger value="b">B</Tabs.Trigger></Tabs.List><Tabs.Content value="a">pa</Tabs.Content><Tabs.Content value="b">pb</Tabs.Content></Tabs>;
}
export const registry = [{ id: "rep", component: Report }];
`,
		"src/pages/index.tsx": `import { registry } from '../components/report';
export default function P() {
  return <main>{registry.map((e) => { var Block = e.component; return <Block key={e.id} />; })}</main>;
}
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	if !strings.Contains(pages[""], "pa") || !strings.Contains(pages[""], "pb") {
		t.Fatalf("tabs not rendered:\n%s", pages[""])
	}
	checkTriggersWired(t, pages[""])
}
