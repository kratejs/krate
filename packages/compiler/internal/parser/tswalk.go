package parser

import (
	"reflect"

	"github.com/kratejs/krate/packages/compiler/ast"
)

// walkAST calls visit for every node (pointer to a struct) reachable from
// root, parents first. A false result skips the node's children.
func walkAST(root any, visit func(node any) bool) {
	var walk func(v reflect.Value)
	walk = func(v reflect.Value) {
		switch v.Kind() {
		case reflect.Pointer:
			if v.IsNil() || v.Elem().Kind() == reflect.Struct && !visit(v.Interface()) {
				return
			}
			walk(v.Elem())
		case reflect.Interface:
			if !v.IsNil() {
				walk(v.Elem())
			}
		case reflect.Struct:
			for i := 0; i < v.NumField(); i++ {
				if v.Type().Field(i).IsExported() {
					walk(v.Field(i))
				}
			}
		case reflect.Slice:
			for i := 0; i < v.Len(); i++ {
				walk(v.Index(i))
			}
		}
	}
	walk(reflect.ValueOf(root))
}

// exprUse says how an expression is used where it appears.
type exprUse int

const (
	useValue exprUse = iota
	// useTarget is written to or deleted.
	useTarget
	// useCallee is called or used as a template tag.
	useCallee
)

var exprType = reflect.TypeOf((*ast.Expr)(nil)).Elem()

var assignOps = map[string]bool{
	"=": true, "+=": true, "-=": true, "*=": true, "/=": true, "%=": true, "**=": true,
	"<<=": true, ">>=": true, ">>>=": true, "&=": true, "|=": true, "^=": true,
	"&&=": true, "||=": true, "??=": true,
}

// exprRewriter replaces expressions: hook returns the replacement for an
// expression, or nil to keep it and visit its children. Names of properties
// are not expressions and are never offered.
type exprRewriter struct {
	hook func(e ast.Expr, use exprUse) ast.Expr
}

func (r *exprRewriter) node(root any) { r.walk(reflect.ValueOf(root)) }

func (r *exprRewriter) expr(e *ast.Expr, use exprUse) {
	if *e == nil {
		return
	}
	if repl := r.hook(*e, use); repl != nil {
		*e = repl
		return
	}
	r.walk(reflect.ValueOf(*e))
}

// target visits an expression that is assigned to, which may be a
// destructuring pattern.
func (r *exprRewriter) target(e *ast.Expr) {
	switch n := (*e).(type) {
	case *ast.ObjectExpr:
		for _, prop := range n.Properties {
			r.expr(&prop.KeyExpr, useValue)
			if b, ok := prop.Value.(*ast.BinaryExpr); ok && b.Op == "=" && !prop.Spread {
				before := b.Left
				r.target(&b.Left)
				r.expr(&b.Right, useValue)
				prop.Shorthand = prop.Shorthand && before == b.Left
				continue
			}
			before := prop.Value
			r.target(&prop.Value)
			prop.Shorthand = prop.Shorthand && before == prop.Value
		}
	case *ast.ArrayExpr:
		for i := range n.Elements {
			switch el := n.Elements[i].(type) {
			case *ast.UnaryExpr:
				if el.Op == "..." {
					r.target(&el.Arg)
					continue
				}
			case *ast.BinaryExpr:
				if el.Op == "=" {
					r.target(&el.Left)
					r.expr(&el.Right, useValue)
					continue
				}
			case nil:
				continue
			}
			r.target(&n.Elements[i])
		}
	case *ast.ParenExpr:
		r.target(&n.Expr)
	default:
		r.expr(e, useTarget)
	}
}

func (r *exprRewriter) walk(v reflect.Value) {
	switch v.Kind() {
	case reflect.Pointer:
		if v.IsNil() {
			return
		}
		switch n := v.Interface().(type) {
		case *ast.BinaryExpr:
			if assignOps[n.Op] {
				r.target(&n.Left)
				r.expr(&n.Right, useValue)
				return
			}
		case *ast.UnaryExpr:
			if n.Op == "++" || n.Op == "--" || n.Op == "delete" {
				r.target(&n.Arg)
				return
			}
		case *ast.ForInStmt:
			if n.Keyword == "" {
				r.target(&n.Left)
				r.expr(&n.Right, useValue)
				r.walk(reflect.ValueOf(n.Body))
				return
			}
		case *ast.MemberExpr:
			r.expr(&n.Object, useValue)
			if n.Computed {
				r.expr(&n.Property, useValue)
			}
			return
		case *ast.CallExpr:
			r.expr(&n.Callee, useCallee)
			for i := range n.Args {
				r.expr(&n.Args[i], useValue)
			}
			return
		case *ast.TaggedTemplateExpr:
			r.expr(&n.Tag, useCallee)
			r.walk(reflect.ValueOf(n.Quasi))
			return
		case *ast.ObjectProp:
			r.expr(&n.KeyExpr, useValue)
			before := n.Value
			r.expr(&n.Value, useValue)
			n.Shorthand = n.Shorthand && before == n.Value
			return
		}
		r.walk(v.Elem())
	case reflect.Interface:
		if v.IsNil() {
			return
		}
		if v.Type() == exprType && v.CanAddr() {
			r.expr(v.Addr().Interface().(*ast.Expr), useValue)
			return
		}
		r.walk(v.Elem())
	case reflect.Struct:
		for i := 0; i < v.NumField(); i++ {
			if v.Type().Field(i).IsExported() {
				r.walk(v.Field(i))
			}
		}
	case reflect.Slice:
		for i := 0; i < v.Len(); i++ {
			r.walk(v.Index(i))
		}
	}
}
