package irtree

import (
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
	"github.com/kratejs/krate/packages/compiler/internal/parser"
)

// Only a row that renders a component gets the constant providers around
// its list; a row of plain elements does not, whatever its strings say.
func TestRowRendersComponent(t *testing.T) {
	cases := map[string]bool{
		`(x) => <li>{x}</li>`:                                  false,
		`(x) => <li title="h(Card)">{"h(Row, x)"}</li>`:        false,
		`(x) => <li>{h(x)}</li>`:                               false,
		`(x) => <Card x={x} />`:                                true,
		`(x) => <ul><Item /></ul>`:                             true,
		`(x) => <li>{x.ok ? <Badge /> : null}</li>`:            true,
		`(x) => { const b = <Badge />; return <li>{b}</li>; }`: true,
		`(x) => <item.view />`:                                 true,
		`(x) => <Link href="/">{x}</Link>`:                     false,
		`renderRow`:                                            false,
	}
	for src, want := range cases {
		l := lexer.New("const row = " + src + ";")
		p := parser.New(l.Tokenize())
		prog := p.ParseProgram()
		if errs := p.Errors(); len(errs) > 0 {
			t.Fatalf("parse %q: %v", src, errs)
		}
		if got := rowRendersComponent(prog); got != want {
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
