package build

import (
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// A namespace a package re-exports (`export * as ui from "./tags"`), imported
// by name and used as member tags in a list the browser renders, resolves to
// the namespace object in the page script.
func TestNamedImportOfReexportedNamespaceInClientRows(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeProjectFile(t, root, "node_modules/@krate/fakeui/package.json", `{"name":"@krate/fakeui","version":"0.1.0","type":"module","main":"src/index.ts"}`)
	writeProjectFile(t, root, "node_modules/@krate/fakeui/src/index.ts", `export * as ui from "./tags.js";`)
	writeProjectFile(t, root, "node_modules/@krate/fakeui/src/tags.tsx", `export function li(props: any) { return <li class="row">{props.children}</li>; }
export function span(props: any) { return <span>{props.children}</span>; }`)
	writeProjectFile(t, root, "src/pages/index.tsx", `import { createSignal } from "@krate/runtime";
import { ui } from "@krate/fakeui";
export default function Page() {
  const [items, setItems] = createSignal([1, 2]);
  return <ul><button onClick={() => setItems([...items(), 3])}>add</button>{items().map((i) => <ui.li key={i}>{i}<ui.span>x</ui.span></ui.li>)}</ul>;
}`)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Skipf("cannot link the runtime package: %v", err)
	}
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = false
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	html := readOutput(t, cfg, "index.html")
	if !strings.Contains(visibleHTML(html), `>1<span>x</span></li>`) {
		t.Errorf("rows not rendered:\n%s", html)
	}
	js := pageJS(t, cfg.OutDir)
	if !strings.Contains(js, `Ui$ns={`) && !strings.Contains(js, `Ui$ns = {`) {
		t.Errorf("the namespace object is not declared for the rows the browser renders:\n%s", js)
	}
}

// untrack(() => expr) is the value of expr on the server; in the browser the
// binding reads nothing, so it runs once.
func TestUntrackFoldsOnServer(t *testing.T) {
	t.Parallel()
	html, outDir := buildCompatSrc(t, `import { createSignal, untrack } from "@krate/runtime";
export default function Page() {
  const [on, setOn] = createSignal(false);
  return <div id="u" onClick={() => setOn(!on())} style={untrack(() => ({ opacity: on() ? 1 : 0.5 }))} title={untrack(() => (on() ? "on" : "off"))}>u</div>;
}`, func(c *config.Config) { c.Minify = false })
	got := strings.ReplaceAll(visibleHTML(html), `"`, "")
	if !strings.Contains(got, `title=off`) || !strings.Contains(got, `style=opacity:0.5`) {
		t.Errorf("untrack values not rendered at build time:\n%s", got)
	}
	if js := pageJS(t, outDir); !strings.Contains(js, "untrack") {
		t.Errorf("the browser binding should keep untrack:\n%s", js)
	}
}

// A program's own untrack is not the runtime's: the build runs it as
// written instead of reading it as the value of its argument.
func TestUntrackUserFunctionNotFolded(t *testing.T) {
	t.Parallel()
	for name, decl := range map[string]string{
		"function": `function untrack(fn: () => string) { return "user-" + fn(); }`,
		"const":    `const untrack = (fn: () => string) => "user-" + fn();`,
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			html, _ := buildCompatSrc(t, `import { createSignal } from "@krate/runtime";
`+decl+`
export default function Page() {
  const [on, setOn] = createSignal(false);
  return <div id="u" onClick={() => setOn(!on())} title={untrack(() => (on() ? "on" : "off"))}>u</div>;
}`, func(c *config.Config) { c.Minify = false })
			got := strings.ReplaceAll(visibleHTML(html), `"`, "")
			if !strings.Contains(got, `title=user-off`) {
				t.Errorf("the local untrack was folded as the runtime's:\n%s", got)
			}
		})
	}
}

// Rows a list renders in the browser call their components with h(), so a
// provider whose value is a build-time constant must be on the context
// stack for them too.
func TestConstantProviderReachesClientRows(t *testing.T) {
	t.Parallel()
	_, outDir := buildCompatSrc(t, `import { createSignal, createContext } from "@krate/runtime";
const Tone = createContext("plain");
function Row(props: any) { const tone = Tone.useContext(); return <li class={tone}>{props.label}</li>; }
export default function Page() {
  const [items, setItems] = createSignal(["a"]);
  return <Tone.Provider value="loud"><button onClick={() => setItems([...items(), "b"])}>add</button><ul>{items().map((i) => <Row key={i} label={i} />)}</ul></Tone.Provider>;
}`, func(c *config.Config) { c.Minify = false })
	js := pageJS(t, outDir)
	if !strings.Contains(js, "krateContextRows(") || !strings.Contains(js, "loud") {
		t.Errorf("rows rendered in the browser do not get the constant provider:\n%s", js)
	}
}

// A row of plain elements gets no constant providers, even when one of its
// strings reads like a component call.
func TestConstantProviderSkipsPlainRows(t *testing.T) {
	t.Parallel()
	_, outDir := buildCompatSrc(t, `import { createSignal, createContext } from "@krate/runtime";
const Tone = createContext("plain");
export default function Page() {
  const [items, setItems] = createSignal(["a"]);
  return <Tone.Provider value="loud"><button onClick={() => setItems([...items(), "b"])}>add</button><ul>{items().map((i) => <li key={i} title="h(Row, i)">{"h(Card) " + i}</li>)}</ul></Tone.Provider>;
}`, func(c *config.Config) { c.Minify = false })
	js := pageJS(t, outDir)
	if !strings.Contains(js, "h(Card)") {
		t.Fatalf("the row is not in the page script:\n%s", js)
	}
	if strings.Contains(js, "krateContextRows(") || strings.Contains(js, "typeof Tone") {
		t.Errorf("a row without components got the constant providers:\n%s", js)
	}
}

// Context values the compiler passes with the props never reach a rest
// parameter (they would render as attributes).
func TestRestPropsSkipContextValues(t *testing.T) {
	t.Parallel()
	html, _ := buildCompatSrc(t, `import { createSignal, createContext } from "@krate/runtime";
const Ctx = createContext(0);
function Item({ label, ...rest }: any) { const n = Ctx.useContext(); return <li {...rest}>{label}{n}</li>; }
export default function Page() {
  const [n, setN] = createSignal(1);
  return <Ctx.Provider value={n()}><button onClick={() => setN(n() + 1)}>+</button><ul><Item label="a" data-x="1" /></ul></Ctx.Provider>;
}`, nil)
	if strings.Contains(html, "__krate_ctx") {
		t.Errorf("a context value leaked into the rest props:\n%s", html)
	}
	if !strings.Contains(visibleHTML(html), `data-x=1`) {
		t.Errorf("rest props not rendered:\n%s", html)
	}
}
