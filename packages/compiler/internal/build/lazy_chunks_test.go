package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// writeFakePackage writes an npm package whose module exports the named
// functions; each returns a marker string the tests look for in the output.
func writeFakePackage(t *testing.T, root, name, source string) {
	t.Helper()
	writeFileRel(t, root, "node_modules/"+name+"/package.json", `{"name":"`+name+`","version":"1.0.0","type":"module","main":"index.js"}`)
	writeFileRel(t, root, "node_modules/"+name+"/index.js", source)
}

// buildLazyProject builds files as a project and returns the page script and
// the lazy chunks by component name.
func buildLazyProject(t *testing.T, root string, minify bool) (page string, lazy map[string]string) {
	t.Helper()
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = minify
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("build: %v\n%s", err, out)
	}
	scripts, _ := filepath.Glob(filepath.Join(cfg.OutDir, "index.*.js"))
	if len(scripts) != 1 {
		t.Fatalf("expected one page script, got %v", scripts)
	}
	data, err := os.ReadFile(scripts[0])
	if err != nil {
		t.Fatal(err)
	}
	lazy = map[string]string{}
	chunks, _ := filepath.Glob(filepath.Join(cfg.OutDir, "lazy-*.js"))
	for _, c := range chunks {
		code, err := os.ReadFile(c)
		if err != nil {
			t.Fatal(err)
		}
		name := strings.TrimPrefix(filepath.Base(c), "lazy-")
		lazy[name[:strings.IndexByte(name, '.')]] = string(code)
	}
	return string(data), lazy
}

// A component rendered inside an element of a lazy() component has an id of
// its own. Its props are registered by the lazy component's scope, so its
// scope must run in the chunk, after that one.
func TestLazyChunkTakesNestedComponents(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/parts/panel.tsx", `
		import { createSignal } from "@krate/runtime";
		function Inner(props: { label: string }) {
			const [n, setN] = createSignal(0);
			return <button id="inner" onClick={() => setN(n() + 1)}>{props.label} {n()}</button>;
		}
		export function Panel(props: { label: string }) {
			return <div id="wrap"><Inner label={props.label} /></div>;
		}
	`)
	writeFileRel(t, root, "src/pages/index.tsx", `
		import { lazy } from "react";
		import { createSignal, Suspense } from "@krate/runtime";
		const Panel = lazy(() => import("../parts/panel").then((m) => ({ default: m.Panel })));
		export default function Page() {
			const [label, setLabel] = createSignal("a");
			return <main>
				<button id="go" onClick={() => setLabel("b")}>{label()}</button>
				<Suspense fallback={<p>loading</p>}><Panel label={label()} /></Suspense>
			</main>;
		}
	`)
	page, lazy := buildLazyProject(t, root, false)
	chunk := lazy["Panel"]
	if chunk == "" {
		t.Fatalf("no lazy-Panel chunk; page script:\n%s", page)
	}
	if strings.Contains(page, "Inner_c0\",") || strings.Contains(page, "setN(") {
		t.Errorf("the nested component hydrates in the page script, before its lazy parent registered its props:\n%s", page)
	}
	reg := strings.Index(chunk, `__krate_props["`)
	scope := strings.Index(chunk, "// component ")
	inner := strings.LastIndex(chunk, "// component ")
	if reg < 0 || inner <= scope || !strings.Contains(chunk[inner:], "setN(") {
		t.Errorf("expected the lazy component's scope, then the nested component's scope, in the chunk:\n%s", chunk)
	}
	if strings.Count(page, "__krateLazy(") != 1 {
		t.Errorf("expected one __krateLazy call:\n%s", page)
	}
}

func tail(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return "..." + s[len(s)-n:]
}
