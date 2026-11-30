package build

import (
	"regexp"
	"strings"
	"testing"
)

// A page generated from generateStaticParams gets its CSS-signal markup,
// rules and ARIA script like any other page, and still reads its params.
func TestCSSSignalsOnGenerateStaticParamsPage(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/x/[id].tsx": `import { createCSSChoice } from '@krate/runtime';
import { Tabs } from '@krate/components';
export function generateStaticParams() { return [{ id: "one" }, { id: "two" }]; }
export default function P(props: { params: { id: string } }) {
  const s = createCSSChoice<string>('a', { options: ['a', 'b'] });
  return <main><h1>{props.params.id}</h1>
    <label {...s.trigger('a')}>A</label><label {...s.trigger('b')}>B</label>
    <div {...s.panel('a')}>pa</div><div {...s.panel('b')}>pb</div>
    <Tabs defaultValue="t1"><Tabs.List><Tabs.Trigger value="t1">T1</Tabs.Trigger></Tabs.List><Tabs.Content value="t1">c1</Tabs.Content></Tabs>
  </main>;
}
`,
		"src/pages/y/[id].tsx": `import { createCSSChoice } from '@krate/runtime';
export function generateStaticParams() { return [{ id: "three" }]; }
export default function P(props: { params: { id: string } }) {
  const s = createCSSChoice<string>('a', { options: ['a', 'b'] });
  return <main><h1>{props.params.id}</h1>
    <label {...s.trigger('a')}>A</label><label {...s.trigger('b')}>B</label>
    <div {...s.panel('a')}>pa</div><div {...s.panel('b')}>pb</div>
  </main>;
}
`,
	}, "x/one", "x/two", "y/three")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	for route, id := range map[string]string{"x/one": "one", "x/two": "two", "y/three": "three"} {
		html := pages[route]
		if !strings.Contains(html, "<h1>"+id+"</h1>") {
			t.Errorf("%s: params not rendered:\n%s", route, html)
		}
		checkTriggersWired(t, html)
		if route != "y/three" && (!strings.Contains(html, "krate-tabs-trigger") || !strings.Contains(html, "data-krate-boot")) {
			t.Errorf("%s: tabs or their ARIA script missing:\n%s", route, html)
		}
		if !regexp.MustCompile(`<link rel=stylesheet href=[^ >]+\.css>`).MatchString(html) {
			t.Errorf("%s: no stylesheet for the CSS-signal rules:\n%s", route, html)
		}
	}
}
