package irtree

import (
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
)

// Only a row that calls a component with h() gets the constant providers
// around its list; a row of plain elements does not.
func TestRowRendersComponent(t *testing.T) {
	cases := map[string]bool{
		`h("li",null,x)`:              false,
		`h( 'li', null)`:              false,
		`h(Card,{x})`:                 true,
		`()=>h("ul",null,h(Item,{}))`: true,
		`each(xs)`:                    false,
		`ui.h(Card)`:                  false,
		`batch(Card)`:                 false,
	}
	for src, want := range cases {
		if got := rowRendersComponent(src); got != want {
			t.Errorf("rowRendersComponent(%q) = %v, want %v", src, got, want)
		}
	}
}

// untrack(() => expr) folds to expr; any other shape is left alone.
func TestUntrackBody(t *testing.T) {
	body := &ast.Literal{Kind: ast.NumberLit, Value: "1"}
	arrow := func(params []*ast.Param, expression bool) *ast.ArrowFn {
		return &ast.ArrowFn{Params: params, Expression: expression, Body: []ast.Stmt{&ast.ReturnStmt{Value: body}}}
	}
	call := func(name string, args ...ast.Expr) *ast.CallExpr {
		return &ast.CallExpr{Callee: &ast.Identifier{Name: name}, Args: args}
	}
	if got := UntrackBody(call("untrack", arrow(nil, true))); got != body {
		t.Fatalf("UntrackBody = %v, want the arrow body", got)
	}
	for _, c := range []*ast.CallExpr{
		call("track", arrow(nil, true)),
		call("untrack"),
		call("untrack", arrow([]*ast.Param{{Name: "x"}}, true)),
		call("untrack", arrow(nil, false)),
		call("untrack", &ast.Identifier{Name: "fn"}),
	} {
		if got := UntrackBody(c); got != nil {
			t.Errorf("UntrackBody(%v) = %v, want nil", c, got)
		}
	}
}
