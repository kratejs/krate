package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// buildChunkProject builds root and returns the build output, the build
// error and the files under dist/chunks by the name before their hash
// (widget-abc123.js is "widget").
func buildChunkProject(t *testing.T, root string, minify bool) (string, error, map[string]string) {
	t.Helper()
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = minify
	out, err := captureBuild(New(root, cfg))
	chunks := map[string]string{}
	files, _ := filepath.Glob(filepath.Join(cfg.OutDir, "chunks", "*-*.js"))
	for _, f := range files {
		code, rerr := os.ReadFile(f)
		if rerr != nil {
			t.Fatal(rerr)
		}
		base := filepath.Base(f)
		chunks[base[:strings.LastIndexByte(base, '-')]] = string(code)
	}
	return out, err, chunks
}

const chunkPage = `
	import { onMount } from "@krate/runtime";
	export default function Page() {
		let slot: HTMLDivElement | undefined;
		let plain: HTMLDivElement | undefined;
		onMount(() => {
			import("../parts/widget").then((m) => m.show(slot!));
			import("../parts/plain").then((m) => m.hello(plain!));
		});
		return <main><div id="slot" ref={slot}></div><div id="plain" ref={plain}></div></main>;
	}
`

// A module with JSX behind import() is compiled by Krate: reactive h() JSX
// and the page's runtime (its exports are page globals), not a second copy of
// the runtime with React.createElement calls. A plain helper keeps the plain
// bundle.
func TestImportChunkIsCompiledByKrate(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.tsx", chunkPage)
	writeFileRel(t, root, "src/parts/widget.tsx", `
		import { createSignal, mount, onMount } from "@krate/runtime";
		import { label } from "./label";
		const START = 2;
		function Widget(props: { step: number }) {
			const [n, setN] = createSignal(START);
			let el: HTMLButtonElement | undefined;
			onMount(() => el!.focus());
			return <button id="w" ref={el} onClick={() => setN(n() + props.step)}>{label(n())}</button>;
		}
		export function show(el: HTMLElement) {
			mount(() => <Widget step={1} />, el);
		}
		export default Widget;
		export const version = "1";
	`)
	writeFileRel(t, root, "src/parts/label.ts", `export function label(n: number) { return "count " + n; }`)
	writeFileRel(t, root, "src/parts/plain.ts", `export function hello(el: HTMLElement) { el.textContent = "hello from a chunk"; }`)

	out, err, chunks := buildChunkProject(t, root, false)
	if err != nil {
		t.Fatalf("build: %v\n%s", err, out)
	}
	widget := chunks["widget"]
	if widget == "" {
		t.Fatalf("no widget chunk was written (chunks: %v)", chunkNames(chunks))
	}
	for _, want := range []string{
		"h('button',", "onClick:()=>setN(", "()=>label(n())", "mount(()=>h(Widget,",
		"function label(", "el = __v", "var START=2", "export { show, Widget as default, version };",
	} {
		if !strings.Contains(widget, want) {
			t.Errorf("widget chunk: missing %q in:\n%s", want, widget)
		}
	}
	for _, bad := range []string{"React.createElement", "function createSignal", "function mount(", "__krateModule(\"START\""} {
		if strings.Contains(widget, bad) {
			t.Errorf("widget chunk: unexpected %q in:\n%s", bad, widget)
		}
	}
	if len(widget) > 2000 {
		t.Errorf("widget chunk is %d bytes: it should hold its own code only", len(widget))
	}
	plain := chunks["plain"]
	if !strings.Contains(plain, "hello from a chunk") || !strings.Contains(plain, "export") {
		t.Errorf("the plain helper chunk changed:\n%s", plain)
	}

	// Minified, the chunk still exports under the names the page calls.
	out, err, chunks = buildChunkProject(t, root, true)
	if err != nil {
		t.Fatalf("minified build: %v\n%s", err, out)
	}
	if w := chunks["widget"]; !strings.Contains(w, " as show") || !strings.Contains(w, " as default") || strings.Contains(w, "React.createElement") {
		t.Errorf("minified widget chunk:\n%s", w)
	}
}

// The packages a compiled chunk calls are bundled into the chunk, a renderer
// component it mounts gets its children as a thunk, and module state the
// chunk creates is keyed apart from the page's.
func TestImportChunkBundlesPackagesAndRendererChildren(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "package.json", `{"name":"chunk-vendor","private":true,"type":"module"}`)
	writeFakePackage(t, root, "fake-engine", `export function mountStage(el, props) { el.dataset.engine = "marker-engine"; return () => {}; }
export function makeStore() { return { n: 0 }; }`)
	writeFileRel(t, root, "src/pages/index.tsx", `
		import { createSignal, onMount } from "@krate/runtime";
		export default function Page() {
			const [color, setColor] = createSignal("red");
			let slot: HTMLDivElement | undefined;
			onMount(() => {
				import("../parts/entry").then((m) => m.show(slot!, () => color()));
			});
			return <main><button id="go" onClick={() => setColor("blue")}>{color()}</button><div id="slot" ref={slot}></div></main>;
		}
	`)
	writeFileRel(t, root, "src/parts/entry.tsx", `
		import { mount } from "@krate/runtime";
		import { makeStore } from "fake-engine";
		import { Stage } from "./stage";
		const store = makeStore();
		export function show(el: HTMLElement, color: () => string) {
			store.n++;
			mount(() => <Stage id="stage"><rect fill={color()} /></Stage>, el);
		}
	`)
	writeFileRel(t, root, "src/parts/stage.tsx", `
		import { onCleanup, onMount } from "@krate/runtime";
		import { mountStage } from "fake-engine";
		export function Stage(props: { id?: string; children?: unknown }) {
			"use renderer";
			let el: HTMLDivElement | undefined;
			onMount(() => { onCleanup(mountStage(el!, () => props)); });
			return <div ref={el} id={props.id}></div>;
		}
	`)
	out, err, chunks := buildChunkProject(t, root, false)
	if err != nil {
		t.Fatalf("build: %v\n%s", err, out)
	}
	entry := chunks["entry"]
	for _, want := range []string{
		"marker-engine", `mountStage=__krateVendor["mountStage"]`, "mount(()=>h(Stage, {id:'stage',children:()=>[h('rect',{fill:()=>color()})]}), el)",
		`__krateModule("chunk:src/parts/entry.tsx:store"`, "el = __v", "export { show };",
	} {
		if !strings.Contains(entry, want) {
			t.Errorf("entry chunk: missing %q in:\n%s", want, tail(entry, 2500))
		}
	}
	pages, _ := filepath.Glob(filepath.Join(root, "dist", "index.*.js"))
	if len(pages) != 1 {
		t.Fatalf("page scripts: %v", pages)
	}
	page, _ := os.ReadFile(pages[0])
	if strings.Contains(string(page), "marker-engine") || strings.Contains(string(page), "mountStage") {
		t.Errorf("the engine is in the page script:\n%s", page)
	}
}

// An import() in a component that several pages render sits in component
// code shared between the pages, not in a page script. Its chunk is written
// all the same.
func TestImportChunkFromSharedComponentCodeIsWritten(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/parts/panel.tsx", `
		import { createSignal, onMount } from "@krate/runtime";
		export function Panel() {
			const [color, setColor] = createSignal("red");
			let slot: HTMLDivElement | undefined;
			onMount(() => {
				const seen = new IntersectionObserver((entries) => {
					if (entries.some((e) => e.isIntersecting)) {
						seen.disconnect();
						import("./widget").then((m) => m.show(slot!, () => color()));
					}
				});
				seen.observe(slot!);
			});
			return <section><button id="go" onClick={() => setColor("blue")}>{color()}</button><div id="slot" ref={slot}></div></section>;
		}
	`)
	writeFileRel(t, root, "src/parts/widget.tsx", `
		import { mount } from "@krate/runtime";
		export function show(el: HTMLElement, color: () => string) {
			mount(() => <p id="w">{color()}</p>, el);
		}
	`)
	page := `import { Panel } from "../parts/panel";
		export default function Page() { return <main><Panel /></main>; }`
	writeFileRel(t, root, "src/pages/index.tsx", page)
	writeFileRel(t, root, "src/pages/other.tsx", page)
	for _, minify := range []bool{true, false} {
		out, err, chunks := buildChunkProject(t, root, minify)
		if err != nil {
			t.Fatalf("minify=%v: build: %v\n%s", minify, err, out)
		}
		if w := chunks["widget"]; !strings.Contains(w, "mount(") || strings.Contains(w, "React.createElement") {
			t.Errorf("minify=%v: widget chunk (chunks: %v):\n%s", minify, chunkNames(chunks), w)
		}
	}
}

// A module that cannot be compiled into a chunk stops the build with a
// diagnostic naming the module and the reason, not with a missing chunk.
func TestImportChunkDiagnostics(t *testing.T) {
	t.Parallel()
	cases := map[string]struct{ source, want string }{
		"package": {`
			import { mount } from "@krate/runtime";
			import { helper } from "fake-helper";
			export { helper };
			export function show(el: HTMLElement) { mount(() => <p>x</p>, el); }
		`, "cannot compile the export helper"},
		"star": {`
			import { mount } from "@krate/runtime";
			export * from "./other";
			export function show(el: HTMLElement) { mount(() => <p>x</p>, el); }
		`, "`export *` is not supported"},
		"none": {`
			import { mount } from "@krate/runtime";
			mount(() => <p>x</p>, document.body);
		`, "the module has no exports"},
	}
	for name, tc := range cases {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			root := t.TempDir()
			writeFileRel(t, root, "src/pages/index.tsx", strings.Replace(chunkPage, `import("../parts/plain").then((m) => m.hello(plain!));`, "", 1))
			writeFileRel(t, root, "src/parts/widget.tsx", tc.source)
			writeFileRel(t, root, "src/parts/other.ts", `export const other = 1;`)
			writeFakePackage(t, root, "fake-helper", `export function helper() { return 1; }`)
			out, err, chunks := buildChunkProject(t, root, false)
			if err == nil {
				t.Fatalf("the build succeeded (chunks: %v)\n%s", chunkNames(chunks), out)
			}
			for _, want := range []string{"KR7149", "import() chunk src/parts/widget.tsx", tc.want} {
				if !strings.Contains(out, want) {
					t.Errorf("missing %q in the build output:\n%s", want, out)
				}
			}
		})
	}
}

func chunkNames(chunks map[string]string) []string {
	out := make([]string, 0, len(chunks))
	for name := range chunks {
		out = append(out, name)
	}
	return out
}

// A layout's client code runs in the script of the pages it wraps: the chunk
// of an import() in a layout is written too.
func TestImportChunkFromLayoutIsWritten(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/_layout.tsx", `
		import { onMount } from "@krate/runtime";
		export default function Layout(props: { children?: unknown }) {
			let slot: HTMLDivElement | undefined;
			onMount(() => { import("../parts/badge").then((m) => m.show(slot!)); });
			return <div id="shell"><div id="badge" ref={slot}></div>{props.children}</div>;
		}
	`)
	writeFileRel(t, root, "src/parts/badge.tsx", `
		import { mount } from "@krate/runtime";
		export function show(el: HTMLElement) { mount(() => <b id="b">new</b>, el); }
	`)
	writeFileRel(t, root, "src/pages/index.tsx", `export default function Page() { return <main><p>home</p></main>; }`)
	out, err, chunks := buildChunkProject(t, root, false)
	if err != nil {
		t.Fatalf("build: %v\n%s", err, out)
	}
	if b := chunks["badge"]; !strings.Contains(b, "mount(()=>h('b',") {
		t.Errorf("badge chunk (chunks: %v):\n%s", chunkNames(chunks), b)
	}
}
