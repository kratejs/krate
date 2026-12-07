package irtree

import "github.com/kratejs/krate/packages/compiler/ast"

// Mount roots.
//
// In a module chunk (BuildModuleChunk) the JSX a function hands to the
// runtime's mount() is where a component tree starts:
// `mount(() => <Scene color={color()} />, el)`. It is lowered like the JSX a
// component returns, so a prop that reads a signal stays a live read and a
// renderer component gets its children as a thunk. Page scripts keep the
// plain h() call for such a callback.
//
// The pass copies what it changes: the function's AST is shared with the
// page builds that bundle the same module.

// mountRootFn returns fn with its mount() callbacks lowered, or fn itself
// when it has none.
func (r *reactifier) mountRootFn(fn *ast.FnDecl) *ast.FnDecl {
	body, changed := r.mountStmts(fn.Body)
	if !changed {
		return fn
	}
	cp := *fn
	cp.Body = body
	return &cp
}

func (r *reactifier) mountStmts(stmts []ast.Stmt) ([]ast.Stmt, bool) {
	var out []ast.Stmt
	for i, stmt := range stmts {
		next, changed := r.mountStmt(stmt)
		if !changed {
			continue
		}
		if out == nil {
			out = append([]ast.Stmt(nil), stmts...)
		}
		out[i] = next
	}
	if out == nil {
		return stmts, false
	}
	return out, true
}

func (r *reactifier) mountStmt(stmt ast.Stmt) (ast.Stmt, bool) {
	switch s := stmt.(type) {
	case *ast.ExprStmt:
		if e, ok := r.mountExpr(s.Expression); ok {
			return &ast.ExprStmt{Position: s.Position, Expression: e}, true
		}
	case *ast.ReturnStmt:
		if e, ok := r.mountExpr(s.Value); ok {
			return &ast.ReturnStmt{Position: s.Position, Value: e}, true
		}
	case *ast.VarStmt:
		var decls []*ast.VarDecl
		for i, d := range s.Decls {
			if d == nil {
				continue
			}
			e, ok := r.mountExpr(d.Init)
			if !ok {
				continue
			}
			if decls == nil {
				decls = append([]*ast.VarDecl(nil), s.Decls...)
			}
			dc := *d
			dc.Init = e
			decls[i] = &dc
		}
		if decls != nil {
			cp := *s
			cp.Decls = decls
			return &cp, true
		}
	case *ast.IfStmt:
		cons, a := r.mountStmts(s.Consequent)
		alt, b := r.mountStmts(s.Alternate)
		if a || b {
			cp := *s
			cp.Consequent, cp.Alternate = cons, alt
			return &cp, true
		}
	case *ast.BlockStmt:
		if body, ok := r.mountStmts(s.Body); ok {
			return &ast.BlockStmt{Position: s.Position, Body: body}, true
		}
	case *ast.TryStmt:
		body, a := r.mountStmts(s.Body)
		fin, b := r.mountStmts(s.Finally)
		if a || b {
			cp := *s
			cp.Body, cp.Finally = body, fin
			return &cp, true
		}
	}
	return stmt, false
}

// mountExpr lowers the mount() calls of an expression: the expression itself,
// the calls it chains on (`load().then(...)`) and the callbacks it passes.
func (r *reactifier) mountExpr(e ast.Expr) (ast.Expr, bool) {
	switch v := e.(type) {
	case *ast.ParenExpr:
		if inner, ok := r.mountExpr(v.Expr); ok {
			return &ast.ParenExpr{Position: v.Position, Expr: inner}, true
		}
	case *ast.AwaitExpr:
		if inner, ok := r.mountExpr(v.Arg); ok {
			return &ast.AwaitExpr{Position: v.Position, Arg: inner}, true
		}
	case *ast.ArrowFn:
		if body, ok := r.mountStmts(v.Body); ok {
			cp := *v
			cp.Body = body
			return &cp, true
		}
	case *ast.CallExpr:
		if id, ok := v.Callee.(*ast.Identifier); ok && id.Name == "mount" && len(v.Args) > 0 {
			if root := r.mountRoot(v.Args[0]); root != nil {
				cp := *v
				cp.Args = append([]ast.Expr{root}, v.Args[1:]...)
				return &cp, true
			}
		}
		changed := false
		callee := v.Callee
		if m, ok := callee.(*ast.MemberExpr); ok {
			if obj, ok := r.mountExpr(m.Object); ok {
				mc := *m
				mc.Object = obj
				callee, changed = &mc, true
			}
		}
		args := v.Args
		copied := false
		for i, a := range v.Args {
			next, ok := r.mountExpr(a)
			if !ok {
				continue
			}
			if !copied {
				args = append([]ast.Expr(nil), v.Args...)
				copied = true
			}
			args[i] = next
			changed = true
		}
		if changed {
			cp := *v
			cp.Callee, cp.Args = callee, args
			return &cp, true
		}
	}
	return e, false
}

// mountRoot returns the callback of a mount() call with the JSX it returns
// in the reactive form, or nil when it does not return JSX.
func (r *reactifier) mountRoot(arg ast.Expr) ast.Expr {
	fn, ok := arg.(*ast.ArrowFn)
	if !ok || fn.Async || len(fn.Params) > 0 {
		return nil
	}
	cp := *fn
	if fn.Expression {
		e := arrowBodyExpr(fn)
		if e == nil || !isJSXRoot(e) {
			return nil
		}
		cp.Body = []ast.Stmt{&ast.ReturnStmt{Value: r.reactifyRoot(e)}}
		return &cp
	}
	if !fnReturnsJSX(fn.Body) {
		return nil
	}
	cp.Body = r.reactifyReturns(fn.Body)
	return &cp
}

func isJSXRoot(e ast.Expr) bool {
	switch unparen(e).(type) {
	case *ast.JSXElement, *ast.JSXFragment:
		return true
	}
	return false
}
