package tsstrip

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/astprint"
)

func TestDirectParseLeavesDefineToEsbuild(t *testing.T) {
	define := Options{Define: map[string]string{
		"process.env.NODE_ENV":     `"production"`,
		"import.meta.env.SSR":      "false",
		"import.meta.env.NODE_ENV": `"production"`,
	}}
	for _, src := range []string{
		"export const a = process.env.NODE_ENV",
		"export const a = process?.env?.NODE_ENV",
		"export const a = process['env']['NODE_ENV']",
		"export const a: boolean = import.meta.env.SSR",
		"export const a = import.meta . env\n.SSR",
		"export const a = proc\\u0065ss.env.NODE_ENV",
		"export const a = process['en\\x76'].NODE_ENV",
		"export const a = `${process.env.NODE_ENV}`",
	} {
		if _, reason := parseDirect("a.ts", src, define); !strings.HasPrefix(reason, "Define") {
			t.Errorf("%q: parsed directly (reason %q)", src, reason)
		}
		prog, errs := Parse("a.ts", src, define)
		if len(errs) > 0 {
			t.Fatalf("%q: %v", src, errs)
		}
		if out := astprint.Print(prog); strings.Contains(out, "NODE_ENV") || strings.Contains(out, "SSR") {
			t.Errorf("%q was not substituted:\n%s", src, out)
		}
	}
	// Naming a variable in text is not reading it.
	for _, src := range []string{
		`export const help = "set process.env.NODE_ENV or import.meta.env.SSR \u003cnow\u003e"`,
		"// process.env.NODE_ENV\nexport const a: number = 1",
		"export const el = <p>process.env.NODE_ENV \\u003c</p>",
		"export const a = process.env.HOME",
	} {
		path := "a.tsx"
		if _, reason := parseDirect(path, src, define); reason != "" {
			t.Errorf("%q: %s", src, reason)
		}
	}
}
