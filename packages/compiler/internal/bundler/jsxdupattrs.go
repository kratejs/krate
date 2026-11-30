package bundler

import (
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/htmlspec"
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

// emptyBooleanAttrDiags reports a boolean HTML attribute set to the empty
// string on an element, directly or through an object literal spread
// (`inert=""`, `{...{ inert: "" }}`). React treats "" as false for these, so
// the attribute is left out, which is rarely what the author meant.
func emptyBooleanAttrDiags(prog *ast.Program, path, src string) []diag.Diagnostic {
	if prog == nil {
		return nil
	}
	var lines []string
	var out []diag.Diagnostic
	report := func(tag, name string, pos ast.Pos) {
		d := diag.Diagnostic{
			File: path, Line: pos.Line, Col: pos.Col,
			Severity: diag.SeverityWarning,
			Message:  "`" + name + "` on <" + tag + "> is an empty string, which a boolean attribute treats as false, so it is left out",
			Hint:     "write `" + name + "` or `" + name + "={true}` to set it, or `" + name + "={false}` to leave it out without this warning",
		}.WithCode(diag.CodeEmptyBooleanAttr)
		if lines == nil {
			lines = strings.Split(src, "\n")
		}
		if pos.Line >= 1 && pos.Line <= len(lines) {
			d.Source = strings.TrimRight(lines[pos.Line-1], "\r")
		}
		out = append(out, d)
	}
	isEmpty := func(e ast.Expr) bool {
		lit, ok := e.(*ast.Literal)
		return ok && lit.Kind == ast.StringLit && lit.Value == ""
	}
	visitStmts(prog.Body, false, func(n any, _ bool) bool {
		el, ok := n.(*ast.JSXElement)
		if !ok || el.Opening == nil {
			return true
		}
		tag := el.Opening.Name
		if tag == "" || tag[0] < 'a' || tag[0] > 'z' || strings.Contains(tag, "-") {
			return true
		}
		for _, a := range el.Opening.Attributes {
			if a == nil {
				continue
			}
			pos := a.Position
			if pos.Line == 0 {
				pos = el.Position
			}
			if !a.Spread {
				if htmlspec.IsBoolean(a.Name) && isEmpty(a.Value) {
					report(tag, a.Name, pos)
				}
				continue
			}
			obj, ok := a.Value.(*ast.ObjectExpr)
			if !ok {
				continue
			}
			for _, p := range obj.Properties {
				if p != nil && !p.Spread && !p.Computed && !p.Method && htmlspec.IsBoolean(p.Key) && isEmpty(p.Value) {
					report(tag, p.Key, pos)
				}
			}
		}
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
