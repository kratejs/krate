package build

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/annotator"
	"github.com/kratejs/krate/packages/compiler/internal/tsstrip"
)

// An import alias binds the local name to the exported constant in the entry
// and in the component modules it imports: a component module that writes
// `import { Layer as KLayer }` renders <KLayer>, so KLayer must be defined in
// the page's hydration code.
func TestMergeModuleConstantsImportAliases(t *testing.T) {
	t.Parallel()
	parse := func(name, src string) *ast.Program {
		prog, errs := tsstrip.Parse(name, src, tsstrip.Options{})
		if len(errs) > 0 {
			t.Fatalf("parse %s: %v", name, errs)
		}
		return prog
	}
	lib := parse("lib.ts", `export const Layer = "Layer"; export const upper = "UP";`)
	editor := parse("editor.tsx", `import { Layer as KLayer, upper } from "./lib"; export function Editor() { return <KLayer />; }`)
	entry := parse("page.tsx", `import { upper as shout } from "./lib"; import { Editor } from "./editor"; export default function P() { return <Editor />; }`)
	consts, inits, _, _ := mergeModuleConstants(entry, []annotator.ModuleSource{
		{Program: lib, Path: "src/lib.ts"},
		{Program: editor, Path: "src/editor.tsx"},
	})
	for _, name := range []string{"KLayer", "shout"} {
		if consts[name] == "" || inits[name] == nil {
			t.Errorf("%s is not bound (consts %q)", name, consts[name])
		}
	}
	if consts["KLayer"] != consts["Layer"] || consts["shout"] != consts["upper"] {
		t.Errorf("aliases bound to the wrong values: %v", consts)
	}
}

// A default import of a project module binds the local name to the module's
// default export: a reference to the exported binding, or the exported
// expression.
func TestBindDefaultImports(t *testing.T) {
	t.Parallel()
	parse := func(name, src string) *ast.Program {
		prog, errs := tsstrip.Parse(name, src, tsstrip.Options{})
		if len(errs) > 0 {
			t.Fatalf("parse %s: %v", name, errs)
		}
		return prog
	}
	dir := t.TempDir()
	files := map[string]string{
		"settings.ts": `const settings = { label: "Widget" }; export default settings;`,
		"limits.ts":   `export default { max: 9 };`,
		"widget.tsx":  `import S from "./settings"; import L from "./limits"; export function Widget() { return <p>{S.label}{L.max}</p>; }`,
		"panel.tsx":   `import Caps from "./limits"; export function Panel() { return <p>{Caps.max}</p>; }`,
		"page.tsx":    `import { Widget } from "./widget"; import { Panel } from "./panel"; export default function P() { return <><Widget /><Panel /></>; }`,
	}
	var extra []annotator.ModuleSource
	for _, name := range []string{"settings.ts", "limits.ts", "widget.tsx", "panel.tsx", "page.tsx"} {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(files[name]), 0o644); err != nil {
			t.Fatal(err)
		}
		if name != "page.tsx" {
			extra = append(extra, annotator.ModuleSource{Program: parse(name, files[name]), Path: path})
		}
	}
	entry := parse("page.tsx", files["page.tsx"])
	consts, inits, _, _ := mergeModuleConstants(entry, extra)
	bindDefaultImports(consts, inits, annotator.ResolverOf(extra), dir, filepath.Join(dir, "page.tsx"), entry, extra)
	if id, ok := inits["S"].(*ast.Identifier); !ok || id.Name != "settings" {
		t.Errorf("S should refer to settings, got %#v", inits["S"])
	}
	if consts["S"] != consts["settings"] || consts["S"] == "" {
		t.Errorf("S folds to %q, settings to %q", consts["S"], consts["settings"])
	}
	// Both importers of limits.ts read one module-level binding that holds
	// the exported expression, so it is evaluated once.
	l, ok := inits["L"].(*ast.Identifier)
	if !ok {
		t.Fatalf("L should refer to the hoisted default export, got %#v", inits["L"])
	}
	if c, ok := inits["Caps"].(*ast.Identifier); !ok || c.Name != l.Name {
		t.Errorf("Caps should share L's binding %q, got %#v", l.Name, inits["Caps"])
	}
	if _, ok := inits[l.Name].(*ast.ObjectExpr); !ok {
		t.Errorf("%s should hold the exported object, got %#v", l.Name, inits[l.Name])
	}
	if consts["L"] == "" || consts["L"] != consts["Caps"] {
		t.Errorf("L folds to %q, Caps to %q", consts["L"], consts["Caps"])
	}
}

// TestDefaultExportedInstanceIsShared: `export default createStore()` imported
// under different names by two client components is one store in the browser:
// both hydration scopes read the same once-per-page module binding.
func TestDefaultExportedInstanceIsShared(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"src/lib/store.ts": `function createStore() { return { hits: [] as string[] }; }
export default createStore();`,
		"src/components/a.tsx": `'use client';
import { useState } from 'react';
import Store from '../lib/store';
export default function A() { const [n, setN] = useState(0); return <button onClick={() => { Store.hits.push('a'); setN(n + 1); }}>{n}</button>; }`,
		"src/components/b.tsx": `'use client';
import { useState } from 'react';
import Shared from '../lib/store';
export default function B() { const [n, setN] = useState(0); return <button onClick={() => setN(Shared.hits.length)}>{n}</button>; }`,
		"src/pages/index.tsx": `import A from '../components/a';
import B from '../components/b';
export default function Home() { return <main><A /><B /></main>; }`,
	})
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, logs())
	}
	js := hydrationScript(t, root, "index.html")
	keys := regexp.MustCompile(`__krateModule\("([^"]+)"`).FindAllStringSubmatch(js, -1)
	seen := map[string]int{}
	for _, k := range keys {
		seen[k[1]]++
	}
	if len(seen) != 1 || len(keys) != 2 {
		t.Fatalf("want both scopes to read one module key, got %v:\n%s", seen, js)
	}
	for k := range seen {
		if !strings.HasPrefix(k, "__krate_default_") {
			t.Errorf("store keyed by an importer's local name %q:\n%s", k, js)
		}
	}
}

// A module path keeps its drive letter: "/C:/..." would be no path on
// Windows, so the package.json that marks krate.vendor files would not be
// read and the engine's module code would leak into the page script.
func TestRootedModulePath(t *testing.T) {
	t.Parallel()
	for in, want := range map[string]string{
		"C:/Users/runneradmin/app/node_modules/@krate/motion/src/engine/drag.ts": "C:/Users/runneradmin/app/node_modules/@krate/motion/src/engine/drag.ts",
		"d:/a/node_modules/x/index.js":                                           "d:/a/node_modules/x/index.js",
		"/home/dev/app/node_modules/x/index.js":                                  "/home/dev/app/node_modules/x/index.js",
		"//server/share/node_modules/x/index.js":                                 "//server/share/node_modules/x/index.js",
		"./node_modules/x/index.js":                                              "/node_modules/x/index.js",
		"node_modules/x/index.js":                                                "/node_modules/x/index.js",
		"src/lib.ts":                                                             "/src/lib.ts",
	} {
		if got := rootedModulePath(in); got != want {
			t.Errorf("rootedModulePath(%q) = %q, want %q", in, got, want)
		}
	}
}

// The krate.vendor files of a Krate package are compiled dependencies; its
// other files are Krate source.
func TestIsExternalModulePathVendorFiles(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	pkg := filepath.Join(root, "node_modules", "@krate", "anim")
	if err := os.MkdirAll(filepath.Join(pkg, "src", "engine"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(pkg, "package.json"), []byte(`{"name":"@krate/anim","krate":{"vendor":["src/engine/"]}}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if !isExternalModulePath(filepath.Join(pkg, "src", "engine", "drag.ts")) {
		t.Error("a krate.vendor file is not a compiled dependency")
	}
	if isExternalModulePath(filepath.Join(pkg, "src", "index.ts")) {
		t.Error("a Krate source file of the package is a compiled dependency")
	}
}
