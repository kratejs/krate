package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// moduleStateFiles has two hydrated components that call a helper of one
// module, which keeps a counter at its top level, and a pure helper.
var moduleStateFiles = map[string]string{
	"src/lib/counter.ts": `var count = 0;
const STEP = 1;
function next() { count += STEP; return count; }
export function bump() { return next(); }
export function label(n: number) { return 'clicks: ' + n; }
`,
	"src/components/first.tsx": `import { createSignal } from '@krate/runtime';
import { bump, label } from '../lib/counter';
export default function First() {
  const [n, setN] = createSignal(0);
  return <button id="first" data-probe="first" onClick={() => setN(bump())}>{label(n())}</button>;
}
`,
	"src/components/second.tsx": `import { createSignal } from '@krate/runtime';
import { bump, label } from '../lib/counter';
export default function Second() {
  const [n, setN] = createSignal(0);
  return <button id="second" data-probe="second" onClick={() => setN(bump() * 10)}>{label(n())}</button>;
}
`,
	"src/pages/index.tsx": `import First from '../components/first';
import Second from '../components/second';
export default function Page() { return <main><First /><Second /></main>; }
`,
}

// A module imported by two hydrated components is one module on the page:
// its state and the helpers that read it are declared once in the page
// script, not once inside each component's scope.
func TestModuleStateSharedByComponents(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), moduleStateFiles, false)
	js := site.pageJS(t, "index.html")
	for _, once := range []string{"var count=", "count += STEP", "function bump(", "function next(", "var STEP="} {
		if n := strings.Count(js, once); n != 1 {
			t.Errorf("page script holds %q %d times, want once:\n%s", once, n, js)
		}
	}
	// The helpers precede the component scopes, outside of them.
	if i, j := strings.Index(js, "function bump("), strings.Index(js, "// component"); i < 0 || j < 0 || i > j {
		t.Errorf("bump should be declared ahead of the component scopes:\n%s", js)
	}
}

// TestBrowserModuleStateSharedByComponents clicks both components: the
// second sees the count the first left.
func TestBrowserModuleStateSharedByComponents(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	b, root := scProject(t, moduleStateFiles)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	res := runProbes(t, browser, base+"/", "#first", "#second", "#first")
	if res.Before["first"] != "clicks: 0" || res.After["first"] != "clicks: 3" || res.After["second"] != "clicks: 20" || len(res.Errors) > 0 {
		t.Errorf("components should share the module's count: %+v", res)
	}
}

// A helper declared once in the page script brings the module statements
// that assign what it reads: tsc lowers `#id` to a bare `var _Handle_id;`
// assigned a WeakMap after the class, and without that statement the
// constructor's `_Handle_id.set` throws.
func TestModuleStateSharedAssignments(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), map[string]string{
		"src/lib/handle.ts": `var _Handle_id;
let made = 0;
class Handle {
  constructor(id: number) { _Handle_id.set(this, id); }
  get id() { return _Handle_id.get(this); }
}
_Handle_id = new WeakMap();
export function make(id: number) { made++; return new Handle(id + made); }
`,
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
import { make } from '../lib/handle';
function Counter() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => setN(make(n()).id)}>{n()}</button>;
}
export default function Page() { return <main><Counter /></main>; }
`,
	}, false)
	js := site.pageJS(t, "index.html")
	decl, assign, scope := strings.Index(js, "var _Handle_id"), strings.Index(js, "new WeakMap"), strings.Index(js, "// component")
	if decl < 0 || assign < 0 || assign < decl || (scope >= 0 && assign > scope) {
		t.Errorf("the WeakMap must be assigned after its declaration, ahead of the component scopes:\n%s", js)
	}
}

// runPagePreamble runs the declarations a page script makes ahead of its
// component scopes, with stand-ins for the runtime, then evaluates probe in
// their scope and returns what it printed. A declaration that reads a
// binding the page script declares later, or not at all, fails here the way
// it fails in the browser.
func runPagePreamble(t *testing.T, js, probe string) string {
	t.Helper()
	if _, err := exec.LookPath("node"); err != nil {
		requireE2E(t, "node is not installed")
	}
	start := strings.Index(js, "refreshSlots();\n")
	end := strings.Index(js, "// component")
	if start < 0 || end < start {
		t.Fatalf("page script has no declarations ahead of its component scopes:\n%s", js)
	}
	script := `var window = globalThis;
window.__krateModule = function (k, f) { var m = window.__mod || (window.__mod = {}); if (!(k in m)) m[k] = f(); return m[k]; };
function refreshSlots() {}
function krateRefsHold() {}
function createSignal(v) { return [function () { return v; }, function (n) { v = n; }]; }
function krateList(items) { return items(); }
function h(tag, props) {
  var kids = Array.prototype.slice.call(arguments, 2).map(function (c) { return typeof c === 'function' ? c() : c; });
  return typeof tag === 'function' ? tag(props || {}) : { tag: tag, kids: kids };
}
(function () {
` + js[start:end] + `
console.log(JSON.stringify(` + probe + `));
})();
`
	file := filepath.Join(t.TempDir(), "preamble.js")
	if err := os.WriteFile(file, []byte(script), 0o644); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", file).CombinedOutput()
	if err != nil {
		t.Fatalf("the page-level declarations threw: %v\n%s\n%s", err, out, js[start:end])
	}
	return strings.TrimSpace(string(out))
}

// A module constant whose initializer runs a helper is declared after the
// constants that helper reads. `store` is created where it is declared, so
// `var store` ahead of `var EMPTY` handed createStore an undefined value.
func TestModuleStateInitializerSeesConstantsReadByHelpers(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), map[string]string{
		"src/lib/once.ts": `export function once<T>(key: string, make: () => T): T {
  const g = globalThis as unknown as { __once?: Record<string, unknown> };
  const reg = g.__once || (g.__once = {});
  if (!Object.prototype.hasOwnProperty.call(reg, key)) reg[key] = make();
  return reg[key] as T;
}
`,
		"src/lib/store.ts": `import { createSignal } from '@krate/runtime';
import { once } from './once';
const EMPTY = { url: '', open: false };
function createStore() {
  const [state, setState] = createSignal(EMPTY);
  return {
    url() { return state().url; },
    show(url: string) { setState({ ...state(), url, open: true }); },
  };
}
export const store = once('store', () => createStore());
let shown = 0;
export function show(url: string) { shown++; store.show(url); return shown; }
`,
		"src/pages/index.tsx": `import { store, show } from '../lib/store';
function Opener() {
  return <button onClick={() => show('/a')}>{store.url()}</button>;
}
export default function Page() { return <main><Opener /></main>; }
`,
	}, false)
	js := site.pageJS(t, "index.html")
	if got := runPagePreamble(t, js, "[store.url(), show('/a'), store.url()]"); got != `["",1,"/a"]` {
		t.Errorf("store should start from EMPTY and take the update, got %s:\n%s", got, js)
	}
}

// A function declared once in the page script brings the components it
// renders and the constants those read. Row reads module state, so it is
// declared in the page script; Glyph and its SHAPES table stayed behind in the
// component scopes, out of Row's sight.
func TestModuleStateReaderSeesComponentConstants(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), map[string]string{
		"src/components/glyph.tsx": `const SHAPES: Record<string, string[]> = { plus: ['M1 1h2', 'M2 0v2'], minus: ['M1 1h2'] };
export function Glyph(props: { name: string }) {
  return <svg viewBox="0 0 4 4">{(SHAPES[props.name] || []).map((d) => <path key={d} d={d} />)}</svg>;
}
`,
		"src/components/row.tsx": `import { createSignal } from '@krate/runtime';
import { Glyph } from './glyph';
let toggles = 0;
function note() { toggles++; return toggles; }
export function Row(props: { label: string }) {
  const [open, setOpen] = createSignal(false);
  return <div><button onClick={() => { note(); setOpen(!open()); }}><Glyph name={open() ? 'minus' : 'plus'} /></button>{props.label}</div>;
}
`,
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
import { Row } from '../components/row';
import { Glyph } from '../components/glyph';
function Names() {
  const [names, setNames] = createSignal(['plus']);
  return <ul onClick={() => setNames([...names(), 'minus'])}>{names().map((n) => <li key={n}><Glyph name={n} /></li>)}</ul>;
}
export default function Page() {
  const [rows, setRows] = createSignal(['a']);
  return <main><Glyph name="plus" /><button onClick={() => setRows([...rows(), 'b'])}>add</button>{rows().map((r) => <Row key={r} label={r} />)}<Names /></main>;
}
`,
	}, false)
	js := site.pageJS(t, "index.html")
	if got := runPagePreamble(t, js, "Row({ label: 'a' })"); !strings.Contains(got, "M2 0v2") {
		t.Errorf("Row should render Glyph's paths, got %s:\n%s", got, js)
	}
	if n := strings.Count(js[:strings.Index(js, "// component")], "function Glyph("); n != 1 {
		t.Errorf("the page script declares Glyph %d times ahead of the component scopes, want once:\n%s", n, js)
	}
}

// A top-level let is declared in the page script with the functions and
// constants its initializer reaches, however many calls away they are.
func TestModuleStateLetInitializerSeesHelpers(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), map[string]string{
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
const BASE = { n: 2 };
const scale = (n: number) => n * BASE.n;
function compute() { return scale(2); }
let total = compute();
function Counter() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => { total++; setN(total); }}>{n()}</button>;
}
export default function Page() { return <main><Counter /></main>; }
`,
	}, false)
	js := site.pageJS(t, "index.html")
	if got := runPagePreamble(t, js, "total"); got != "4" {
		t.Errorf("total should start at compute(), got %s:\n%s", got, js)
	}
}

// runPageScript runs a whole page script with stand-ins for the runtime and
// returns the errors its component scopes reported, the text binding before
// and after the first click handler ran.
func runPageScript(t *testing.T, js string) string {
	t.Helper()
	if _, err := exec.LookPath("node"); err != nil {
		requireE2E(t, "node is not installed")
		t.Skip("node is not installed")
	}
	script := `var window = globalThis, errors = [], texts = [], handlers = [];
window.__krateModule = function (k, f) { var m = window.__mod || (window.__mod = {}); if (!(k in m)) m[k] = f(); return m[k]; };
window.__ku = function (k, a) { return window.__krate_c[k](a); };
function refreshSlots() {}
function __krateScopeErr(e) { errors.push(String(e)); }
function createSignal(v) { return [function () { return v; }, function (n) { v = n; }]; }
function kbindText(id, fn) { texts.push(fn); }
function kbindHandler(id, name, fn) { handlers.push(fn); }
` + js + `
var before = texts.map(function (f) { return f(); });
handlers.forEach(function (f) { f(); });
console.log(JSON.stringify({ errors: errors, before: before, after: texts.map(function (f) { return f(); }) }));
`
	file := filepath.Join(t.TempDir(), "page.js")
	if err := os.WriteFile(file, []byte(script), 0o644); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", file).CombinedOutput()
	if err != nil {
		t.Fatalf("the page script threw: %v\n%s\n%s", err, out, js)
	}
	return strings.TrimSpace(string(out))
}

// A module constant built at load by a hoisted function that calls an
// exported arrow function declared in the same module: the arrow is declared
// ahead of the constant in the page script, as in the module. The page itself
// is the only component, so the module state stays in its scope.
func TestModuleStateInitializerCallsExportedArrowThroughHoistedFunction(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), map[string]string{
		"src/lib/table.ts": `export const at = (list: number[], i: number) => list[i % list.length];
const BASE = [10, 20, 30];
function weight(i: number) { return at(BASE, i) * 2; }
export const WEIGHTS = [weight(0), weight(1), weight(4)];
export function total() { return WEIGHTS.reduce((a, b) => a + b, 0); }
`,
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
import { WEIGHTS, total } from '../lib/table';
export default function Page() {
  const [n, setN] = createSignal(0);
  return <main><button onClick={() => setN(n() + total())}>{WEIGHTS.join(',')} {n()}</button></main>;
}
`,
	}, false)
	js := site.pageJS(t, "index.html")
	if got := runPageScript(t, js); got != `{"errors":[],"before":[0],"after":[100]}` {
		t.Errorf("the module constant should be built from the arrow function, got %s:\n%s", got, js)
	}
}

// The same module read by two components is declared once ahead of the
// component scopes; the arrow function still precedes the constant that a
// hoisted function builds with it.
func TestSharedModuleStateInitializerCallsExportedArrowThroughHoistedFunction(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), map[string]string{
		"src/lib/table.ts": `export const at = (list: number[], i: number) => list[i % list.length];
const BASE = [10, 20, 30];
function weight(i: number) { return at(BASE, i) * 2; }
export const WEIGHTS = [weight(0), weight(1), weight(4)];
export function total() { return WEIGHTS.reduce((a, b) => a + b, 0); }
`,
		"src/components/first.tsx": `import { createSignal } from '@krate/runtime';
import { WEIGHTS, total } from '../lib/table';
export default function First() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => setN(n() + total())}>{WEIGHTS.join(',')} {n()}</button>;
}
`,
		"src/components/second.tsx": `import { createSignal } from '@krate/runtime';
import { WEIGHTS } from '../lib/table';
export default function Second() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => setN(n() + WEIGHTS.length)}>{n()}</button>;
}
`,
		"src/pages/index.tsx": `import First from '../components/first';
import Second from '../components/second';
export default function Page() { return <main><First /><Second /></main>; }
`,
	}, false)
	js := site.pageJS(t, "index.html")
	if got := runPageScript(t, js); !strings.HasPrefix(got, `{"errors":[],`) {
		t.Errorf("the shared module constant should be built from the arrow function, got %s:\n%s", got, js)
	}
}

// A module-level `const { api, read } = make(...)` where make returns an object
// keyed `api` and `read`: the destructured names are declared after the record
// the call is stored in, even though make's text mentions them (as object
// keys), so the record is not pushed behind them.
func TestModuleDestructuredFactoryResultKeepsItsRecordFirst(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), map[string]string{
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
function make(start: number) {
  let value = start;
  const bump = () => { value += 1; };
  function read() { return value; }
  return { api: { bump }, read };
}
const { api, read } = make(5);
export default function Page() {
  const [n, setN] = createSignal(0);
  return <main><button onClick={() => { api.bump(); setN(read()); }}>{n()}</button></main>;
}
`,
	}, false)
	js := site.pageJS(t, "index.html")
	if got := runPageScript(t, js); got != `{"errors":[],"before":[0],"after":[6]}` {
		t.Errorf("the destructured names should follow the stored result, got %s:\n%s", got, js)
	}
}
