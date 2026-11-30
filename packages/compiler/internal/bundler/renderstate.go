package bundler

import (
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

// renderModuleStateDiags reports a component that changes a module-level
// variable while it renders (`var seq = 0; function Item() { ++seq; ... }`).
// Each build-time render starts from the variable's initial value, so the
// instances do not see each other's changes (and the browser, which renders
// the hydrated ones again, counts differently). Writes inside event handlers,
// effects and other nested functions are not renders and are not reported.
func renderModuleStateDiags(prog *ast.Program, path, src string) []diag.Diagnostic {
	if prog == nil {
		return nil
	}
	mutable := map[string]bool{}
	type comp struct {
		name   string
		params []*ast.Param
		body   []ast.Stmt
	}
	var comps []comp
	for _, stmt := range prog.Body {
		if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Declaration != nil {
			stmt = exp.Declaration
		}
		switch s := stmt.(type) {
		case *ast.VarStmt:
			for _, d := range s.Decls {
				if d == nil || d.Name == "" {
					continue
				}
				if s.Kind != ast.VarConst {
					mutable[d.Name] = true
				}
				if isComponentName(d.Name) {
					if f, ok := d.Init.(*ast.ArrowFn); ok && !f.Expression {
						comps = append(comps, comp{d.Name, f.Params, f.Body})
					}
				}
			}
		case *ast.FnDecl:
			if isComponentName(s.Name) {
				comps = append(comps, comp{s.Name, s.Params, s.Body})
			}
		}
	}
	if len(mutable) == 0 || len(comps) == 0 {
		return nil
	}
	var lines []string
	var out []diag.Diagnostic
	for _, c := range comps {
		local := map[string]bool{}
		for _, p := range c.params {
			if p != nil {
				local[p.Name] = true
			}
		}
		visitStmts(c.body, false, func(n any, inFn bool) bool {
			switch s := n.(type) {
			case *ast.VarStmt:
				for _, d := range s.Decls {
					if d != nil {
						local[d.Name] = true
					}
				}
			case *ast.FnDecl:
				local[s.Name] = true
			}
			return true
		})
		seen := map[string]bool{}
		visitStmts(c.body, false, func(n any, inFn bool) bool {
			if inFn {
				return false
			}
			var target ast.Expr
			var pos ast.Pos
			switch e := n.(type) {
			case *ast.UnaryExpr:
				if e.Op == "++" || e.Op == "--" {
					target, pos = e.Arg, e.Position
				}
			case *ast.BinaryExpr:
				if assignOps[e.Op] {
					target, pos = e.Left, e.Position
				}
			}
			id, ok := target.(*ast.Identifier)
			if !ok || !mutable[id.Name] || local[id.Name] || seen[id.Name] {
				return true
			}
			seen[id.Name] = true
			if pos.Line == 0 {
				pos = id.Position
			}
			d := diag.Diagnostic{
				File: path, Line: pos.Line, Col: pos.Col,
				Severity: diag.SeverityWarning,
				Message:  "<" + c.name + "> changes the module variable `" + id.Name + "` while it renders; each build-time render starts from its initial value, so instances do not see each other's changes",
				Hint:     "for a unique id per instance use useId(); otherwise compute the value from props, or change it in an event handler or effect",
			}.WithCode(diag.CodeRenderModuleState)
			if lines == nil {
				lines = strings.Split(src, "\n")
			}
			if pos.Line >= 1 && pos.Line <= len(lines) {
				d.Source = strings.TrimRight(lines[pos.Line-1], "\r")
			}
			out = append(out, d)
			return true
		})
	}
	return out
}
