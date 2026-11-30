package tsstrip

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/astprint"
)

func TestParseDefinesEnvInJavaScript(t *testing.T) {
	opts := Options{Define: map[string]string{
		"process.env.KRATE_PUBLIC_KEY":     `"pk"`,
		"import.meta.env.KRATE_PUBLIC_KEY": `"pk"`,
		"process.env.NODE_ENV":             `"production"`,
	}}
	for _, path := range []string{"env.js", "env.mjs", "env.jsx"} {
		src := "export const env = { key: process.env.KRATE_PUBLIC_KEY, other: process.env.SECRET };\n" +
			"export var isProd = process.env.NODE_ENV === \"production\";\n" +
			"export const meta = import.meta.env.KRATE_PUBLIC_KEY;\n"
		prog, errs := Parse(path, src, opts)
		if len(errs) > 0 {
			t.Fatalf("%s: %v", path, errs)
		}
		out := astprint.Print(prog)
		for _, w := range []string{`key: "pk"`, `isProd = true`, `meta = "pk"`, `process.env.SECRET`} {
			if !strings.Contains(out, w) {
				t.Errorf("%s: want %q in:\n%s", path, w, out)
			}
		}
		// Positions still point into the source as written.
		var other ast.Expr
		for _, stmt := range prog.Body {
			if ex, ok := stmt.(*ast.ExportStmt); ok {
				if vs, ok := ex.Declaration.(*ast.VarStmt); ok && vs.Decls[0].Name == "isProd" {
					other = vs.Decls[0].Init
				}
			}
		}
		if other == nil || other.Pos().Line != 2 {
			t.Errorf("%s: isProd init at %+v, want line 2", path, other)
		}
	}
	// Without Define, or without an env read, JS is parsed as written.
	prog, errs := Parse("m.js", "export const a = process.env.KRATE_PUBLIC_KEY;\n", Options{})
	if len(errs) > 0 || !strings.Contains(astprint.Print(prog), "process.env.KRATE_PUBLIC_KEY") {
		t.Errorf("JS without Define must be parsed as written: %v", errs)
	}
}
