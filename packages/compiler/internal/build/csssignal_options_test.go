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

// Panels spread in the rows of a `.map()` over a build-time array are unrolled
// like the markup around them; a panel of phrasing content inside a <p> keeps
// the paragraph valid.
func TestCSSSignalPanelsInMapRows(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import { createCSSChoice } from '@krate/runtime';
const PLANS = [{ m: "$24", a: "$20" }, { m: "$48", a: "$40" }];
function Prices() {
  const period = createCSSChoice<string>('annual', { options: ['monthly', 'annual'] });
  return (<div>
    <label {...period.trigger('monthly')}>Monthly</label><label {...period.trigger('annual')}>Annual</label>
    {PLANS.map((p) => <p><span {...period.panel('monthly')}>{p.m}</span><span {...period.panel('annual')}>{p.a}</span></p>)}
  </div>);
}
export default function P() { return <main><Prices /></main>; }
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	for _, want := range []string{
		`<p><span class=krc0-p-monthly><span>$24</span></span><span class=krc0-p-annual><span>$20</span></span></p>`,
		`<span class=krc0-p-annual><span>$40</span></span>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
	checkTriggersWired(t, html)
}

// Rows that a list renders in the browser cannot hold CSS-signal parts; the
// build says so instead of shipping a row template that reads the handle.
func TestCSSSignalPanelsInRuntimeListRowsFail(t *testing.T) {
	_, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import { createCSSChoice, createSignal } from '@krate/runtime';
function Prices() {
  const period = createCSSChoice<string>('annual', { options: ['monthly', 'annual'] });
  const [rows, setRows] = createSignal([{ m: "$24", a: "$20" }]);
  return (<div>
    <button onClick={() => setRows([])}>clear</button>
    <label {...period.trigger('monthly')}>Monthly</label><label {...period.trigger('annual')}>Annual</label>
    {rows().map((p) => <p><span {...period.panel('monthly')}>{p.m}</span></p>)}
  </div>);
}
export default function P() { return <main><Prices /></main>; }
`,
	}, "")
	if err == nil || !strings.Contains(err.Error(), "rows of a list that changes in the browser") {
		t.Fatalf("want a list rows error, got %v", err)
	}
}
