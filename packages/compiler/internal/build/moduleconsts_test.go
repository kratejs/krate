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
		"page.tsx":    `import { Widget } from "./widget"; export default function P() { return <Widget />; }`,
	}
	var extra []annotator.ModuleSource
	for _, name := range []string{"settings.ts", "limits.ts", "widget.tsx", "page.tsx"} {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(files[name]), 0o644); err != nil {
			t.Fatal(err)
		}
		if name != "page.tsx" {
			extra = append(extra, annotator.ModuleSource{Program: parse(name, files[name]), Path: path})
		}
	}
	entry := parse("page.tsx", files["page.tsx"])
	consts, inits, _ := mergeModuleConstants(entry, extra)
	bindDefaultImports(consts, inits, annotator.ResolverOf(extra), filepath.Join(dir, "page.tsx"), entry, extra)
	if id, ok := inits["S"].(*ast.Identifier); !ok || id.Name != "settings" {
		t.Errorf("S should refer to settings, got %#v", inits["S"])
	}
	if consts["S"] != consts["settings"] || consts["S"] == "" {
		t.Errorf("S folds to %q, settings to %q", consts["S"], consts["settings"])
	}
	if _, ok := inits["L"].(*ast.ObjectExpr); !ok {
		t.Errorf("L should be bound to the exported object, got %#v", inits["L"])
	}
}
