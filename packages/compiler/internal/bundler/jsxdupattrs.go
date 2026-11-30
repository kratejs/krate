package bundler

import (
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

// dedupeJSXAttrs drops each JSX attribute that a later attribute of the same
// name on the same element overrides, so the later one wins as it does in
// React, and reports each override (TypeScript's TS17001).
func dedupeJSXAttrs(prog *ast.Program, path, src string) []diag.Diagnostic {
	if prog == nil {
		return nil
	}
	var lines []string
	var out []diag.Diagnostic
	visitStmts(prog.Body, false, func(n any, _ bool) bool {
		el, ok := n.(*ast.JSXElement)
		if !ok || el.Opening == nil || len(el.Opening.Attributes) < 2 {
			return true
		}
		attrs := el.Opening.Attributes
		last := make(map[string]int, len(attrs))
		for i, a := range attrs {
			if a != nil && !a.Spread && a.Name != "" {
				last[a.Name] = i
			}
		}
		if len(last) == countNamed(attrs) {
			return true
		}
		kept := make([]*ast.JSXAttr, 0, len(last))
		for i, a := range attrs {
			if a == nil || a.Spread || a.Name == "" || last[a.Name] == i {
				kept = append(kept, a)
				continue
			}
			later := attrs[last[a.Name]]
			pos := later.Position
			if pos.Line == 0 {
				pos = el.Position
			}
			d := diag.Diagnostic{
				File: path, Line: pos.Line, Col: pos.Col,
				Severity: diag.SeverityWarning,
				Message:  "<" + el.Opening.Name + "> has the attribute `" + a.Name + "` more than once; the last one wins",
				Hint:     "remove the earlier `" + a.Name + "`, or merge the values into one attribute",
			}.WithCode(diag.CodeDuplicateJSXAttr)
			if lines == nil {
				lines = strings.Split(src, "\n")
			}
			if pos.Line >= 1 && pos.Line <= len(lines) {
				d.Source = strings.TrimRight(lines[pos.Line-1], "\r")
			}
			out = append(out, d)
		}
		el.Opening.Attributes = kept
		return true
	})
	return out
}

func countNamed(attrs []*ast.JSXAttr) int {
	n := 0
	for _, a := range attrs {
		if a != nil && !a.Spread && a.Name != "" {
			n++
		}
	}
	return n
}
