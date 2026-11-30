package build

import (
	"regexp"
	"strings"
	"testing"
)

// A component that wraps a scope root or a scope part keeps the parts wired to
// the root's scope.
func TestCSSSignalWrappedScopeRootAndPart(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import { Tabs } from '@krate/components';
function MyTabs(props: { children?: any }) { return <Tabs defaultValue="a">{props.children}</Tabs>; }
function MyTrigger(props: { value: string; children?: any }) { return <Tabs.Trigger value={props.value}>{props.children}</Tabs.Trigger>; }
export default function P() {
  return <main>
    <MyTabs><Tabs.List><Tabs.Trigger value="a">A</Tabs.Trigger><Tabs.Trigger value="b">B</Tabs.Trigger></Tabs.List><Tabs.Content value="a">pa</Tabs.Content><Tabs.Content value="b">pb</Tabs.Content></MyTabs>
    <Tabs defaultValue="c"><Tabs.List><MyTrigger value="c">C</MyTrigger><MyTrigger value="d">D</MyTrigger></Tabs.List><Tabs.Content value="c">pc</Tabs.Content><Tabs.Content value="d">pd</Tabs.Content></Tabs>
  </main>;
}
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	if n := strings.Count(html, "<label class=\"krate-tabs-trigger"); n != 4 {
		t.Errorf("want 4 trigger labels, got %d:\n%s", n, html)
	}
	for _, v := range []string{"a", "b", "c", "d"} {
		if !regexp.MustCompile(`<input type=radio[^>]* id=[^ >]+-` + v + ` value=` + v + ` `).MatchString(html) {
			t.Errorf("no controller radio for %q:\n%s", v, html)
		}
	}
	checkTriggersWired(t, html)
}

// A wrapped part rendered outside any scope root fails the build instead of
// rendering a plain button.
func TestCSSSignalWrappedPartOutsideRootFails(t *testing.T) {
	_, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import { Tabs } from '@krate/components';
function MyTrigger(props: { value: string; children?: any }) { return <Tabs.Trigger value={props.value}>{props.children}</Tabs.Trigger>; }
export default function P() { return <main><MyTrigger value="a">A</MyTrigger></main>; }
`,
	}, "")
	if err == nil || !strings.Contains(err.Error(), "not bound to a scope handle") {
		t.Fatalf("want an unbound scope helper error, got %v", err)
	}
}
