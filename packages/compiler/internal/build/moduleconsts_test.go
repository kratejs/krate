package build

import (
	"os"
	"path/filepath"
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
	consts, inits, _ := mergeModuleConstants(entry, []annotator.ModuleSource{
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
