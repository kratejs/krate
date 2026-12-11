package bundler

import (
	"strings"

	"github.com/kratejs/krate/packages/compiler/ast"
)

// The build-time renderer treats a component's single parameter as the props
// object only when it is called `props` (call-site attributes become bindings
// under that name). Any other name, `function Box(p)`, would otherwise see
// every prop as undefined as soon as the page also reads a module constant.
// normalizePropsParam gives such a parameter the conventional name, so the one
// convention holds however the author spells it.

// normalizePropsParam renames the lone plain parameter of each top-level
// component (a capitalised function or arrow const) to `props`. A local the
// component itself declares as `props` (esbuild's `props = __objRest(...)`)
// is renamed out of the way first, since the renderer would read it as the
// props object. A component that reads a module-level `props` is left alone.
// With localsOnly (package code) only components with such a local change.
func normalizePropsParam(prog *ast.Program, localsOnly bool) {
	moduleProps := moduleBindsName(prog, "props")
	for _, stmt := range prog.Body {
		if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Declaration != nil {
			stmt = exp.Declaration
		}
		switch s := stmt.(type) {
		case *ast.FnDecl:
			if isComponentName(s.Name) && (len(s.Params) != 1 || s.Params[0] == nil || s.Params[0].Name != s.Name) {
				renamePropsParam(s, s.Params, moduleProps, localsOnly)
			}
		case *ast.VarStmt:
			for _, d := range s.Decls {
				if d == nil || !isComponentName(d.Name) {
					continue
				}
				if arrow, ok := d.Init.(*ast.ArrowFn); ok {
					renamePropsParam(arrow, arrow.Params, moduleProps, localsOnly)
				}
			}
		}
	}
}

// localPropsName is what a component's own `props` local becomes.
const localPropsName = "props$l"

// moduleBindsName reports whether the module declares or imports name at
// the top level.
func moduleBindsName(prog *ast.Program, name string) bool {
	for _, stmt := range prog.Body {
		if exp, ok := stmt.(*ast.ExportStmt); ok && exp.Declaration != nil {
			stmt = exp.Declaration
		}
		if imp, ok := stmt.(*ast.ImportStmt); ok {
			if imp.Default == name || imp.Namespace == name {
				return true
			}
			for _, n := range imp.Named {
				if n.Local == name {
					return true
				}
			}
			continue
		}
		for _, n := range declaredNames(stmt) {
			if n == name {
				return true
			}
		}
	}
	return false
}

func isComponentName(name string) bool {
	return name != "" && name[0] >= 'A' && name[0] <= 'Z'
}

// renamePropsParam renames params[0] to `props` throughout fn when that is the
// only parameter and a plain identifier.
func renamePropsParam(fn any, params []*ast.Param, moduleProps, localsOnly bool) {
	if len(params) != 1 {
		return
	}
	p := params[0]
	if p == nil || p.Name == "" || p.Name == "props" || p.Pattern != "" || p.Target != nil || p.IsRest {
		return
	}
	// `Layout(children)` receives the children directly, and keeps doing so.
	if p.Name == "children" || strings.ContainsAny(p.Name, "{[.") {
		return
	}
	renames := map[string]string{p.Name: "props"}
	if usesName(fn, "props") {
		if moduleProps || !declaresName(fn, "props") || usesName(fn, localPropsName) {
			return
		}
		renames["props"] = localPropsName
	} else if localsOnly {
		return
	}
	var wrapped ast.Stmt
	switch f := fn.(type) {
	case *ast.FnDecl:
		wrapped = f
	case *ast.ArrowFn:
		// Wrap the arrow in a statement so the program-level renamer reaches it.
		wrapped = &ast.ExprStmt{Expression: f}
	}
	applyRenames(&ast.Program{Body: []ast.Stmt{wrapped}}, renames)
}

// usesName reports whether the function declares or references an identifier
// called name anywhere inside it.
func usesName(fn any, name string) bool {
	found := false
	check := func(n any, _ bool) bool {
		switch x := n.(type) {
		case *ast.Identifier:
			if x.Name == name {
				found = true
			}
		case *ast.FnDecl:
			if x.Name == name {
				found = true
			}
			for _, p := range x.Params {
				if paramMentions(p, name) {
					found = true
				}
			}
		case *ast.ArrowFn:
			for _, p := range x.Params {
				if paramMentions(p, name) {
					found = true
				}
			}
		case *ast.VarStmt:
			for _, d := range x.Decls {
				if d != nil && declMentions(d, name) {
					found = true
				}
			}
		}
		return !found
	}
	switch f := fn.(type) {
	case *ast.FnDecl:
		for _, p := range f.Params {
			if paramMentions(p, name) {
				return true
			}
		}
		visitStmts(f.Body, false, check)
	case *ast.ArrowFn:
		for _, p := range f.Params {
			if paramMentions(p, name) {
				return true
			}
		}
		visitStmts(f.Body, false, check)
	}
	return found
}

// declaresName reports whether a binding called name is declared inside fn
// (a variable, a function or a nested function's parameter).
func declaresName(fn any, name string) bool {
	found := false
	check := func(n any, _ bool) bool {
		switch x := n.(type) {
		case *ast.FnDecl:
			if x.Name == name {
				found = true
			}
			for _, p := range x.Params {
				if paramMentions(p, name) {
					found = true
				}
			}
		case *ast.ArrowFn:
			for _, p := range x.Params {
				if paramMentions(p, name) {
					found = true
				}
			}
		case *ast.VarStmt:
			for _, d := range x.Decls {
				if d != nil && declMentions(d, name) {
					found = true
				}
			}
		}
		return !found
	}
	switch f := fn.(type) {
	case *ast.FnDecl:
		visitStmts(f.Body, false, check)
	case *ast.ArrowFn:
		visitStmts(f.Body, false, check)
	}
	return found
}

func paramMentions(p *ast.Param, name string) bool {
	if p == nil {
		return false
	}
	return p.Name == name || strings.Contains(p.Pattern, name)
}

func declMentions(d *ast.VarDecl, name string) bool {
	if d.Name == name || d.RestName == name {
		return true
	}
	for _, n := range d.Names {
		if n == name {
			return true
		}
	}
	return false
}
