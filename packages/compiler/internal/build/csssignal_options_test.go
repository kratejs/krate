package build

import (
	"regexp"
	"strings"
	"testing"
)

// radioValues lists the values of the controller radios in html.
func radioValues(html string) []string {
	var out []string
	for _, m := range regexp.MustCompile(`<input type=radio[^>]* value=("[^"]*"|[^ >]+)`).FindAllStringSubmatch(html, -1) {
		out = append(out, strings.Trim(m[1], `"`))
	}
	return out
}

// A component's `value` prop inside a scope root is an option only when the
// component is one of the root's parts.
func TestCSSSignalOptionsIgnoreNonPartValues(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import { Dialog } from '@krate/components';
function Field(props: { value?: string }) { return <input value={props.value} />; }
export default function P() {
  return <main><Dialog label="A"><Dialog.Trigger>Open</Dialog.Trigger><Dialog.Content><Field value="Editor" /></Dialog.Content></Dialog></main>;
}
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	if got := strings.Join(radioValues(pages[""]), ","); got != ",on" {
		t.Errorf("radios = %q, want the closed and the default option only:\n%s", got, pages[""])
	}
}

// Declared options are the universe, and literal helper arguments in a part
// count as options when the call site gives no values.
func TestCSSSignalOptionsDeclaredAndLiteralParts(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import { createScope, createCSSGroup, createCSSChoice } from '@krate/runtime';
const Ctx = createScope<string>();
function D(props: any) { const s = createCSSGroup(null); return <Ctx.Provider value={s}><div class="d">{props.children}</div></Ctx.Provider>; }
function T(props: any) { const s = Ctx.use(); return <button type="button" {...s.trigger('on')}>{props.children}</button>; }
function C(props: any) { const s = Ctx.use(); return <div class="c" {...s.panel('on')}>{props.children}</div>; }
D.Trigger = T; D.Content = C;
const PCtx = createScope<string>();
function Plan(props: any) { const s = createCSSChoice<string>('a', { options: ['a', 'b', 'c'] }); return <PCtx.Provider value={s}><div class="plan">{props.children}</div></PCtx.Provider>; }
function PlanTab(props: any) { const s = PCtx.use(); return <button type="button" {...s.trigger(props.value)}>{props.children}</button>; }
Plan.Tab = PlanTab;
export default function P() {
  return <main>
    <D><D.Trigger>Open</D.Trigger><D.Content>body</D.Content></D>
    <Plan defaultValue="b"><Plan.Tab value="a">A</Plan.Tab><Plan.Tab value="b">B</Plan.Tab></Plan>
  </main>;
}
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	if got := strings.Join(radioValues(html), ","); got != ",on,a,b,c" {
		t.Errorf("radios = %q, want ,on,a,b,c:\n%s", got, html)
	}
	if !regexp.MustCompile(`<input type=radio[^>]* value=b [^>]*checked`).MatchString(html) {
		t.Errorf("defaultValue b is not checked:\n%s", html)
	}
	checkTriggersWired(t, html)
}
