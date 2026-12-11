package irtree

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsxsrc"
)

func devSrcElement(t *testing.T, src string) *ast.JSXElement {
	t.Helper()
	prog, errs := jsxsrc.Parse("src/a.tsx", src)
	if len(errs) > 0 {
		t.Fatal(errs)
	}
	jsxsrc.Annotate(prog, "src/a.tsx")
	els := jsxsrc.Elements(prog)
	if len(els) == 0 {
		t.Fatal("no element")
	}
	return els[0].El
}

func TestGenerateJSXJSSourceLocations(t *testing.T) {
	t.Parallel()
	el := devSrcElement(t, "const a = <ul>{xs.map((x) => <li>{x}</li>)}<Row label=\"r\" /></ul>;\n")
	js := generateJSXJS(el, nil)
	for _, want := range []string{
		`h('ul',{'data-krate-src':'src/a.tsx:1:11'}`,
		`h('li',{'data-krate-src':'src/a.tsx:1:30','data-krate-dyn':'map'}`,
		devCompJS + `(h(Row,{label:'r'}),'Row@src/a.tsx:1:44')`,
	} {
		if !strings.Contains(js, want) {
			t.Errorf("missing %s in\n%s", want, js)
		}
	}
	// Without source locations nothing changes.
	prog, _ := jsxsrc.Parse("src/a.tsx", "const a = <Row label=\"r\" />;\n")
	if js := generateJSXJS(jsxsrc.Elements(prog)[0].El, nil); js != `h(Row,{label:'r'})` {
		t.Errorf("plain build: %s", js)
	}
}

func TestMarkCallSiteRoots(t *testing.T) {
	t.Parallel()
	prog, _ := jsxsrc.Parse("src/a.tsx", "const a = <>{ok ? <p data-krate-comp=\"In@b.tsx:1:1\" /> : <Row />}<span /></>;\n")
	var frag *ast.JSXFragment
	jsxsrc.Walk(prog, func(n any, _ []any) bool {
		if f, ok := n.(*ast.JSXFragment); ok && frag == nil {
			frag = f
		}
		return true
	})
	// The fragment's direct children are roots; a conditional inside a
	// container is only reached through a ternary at the top.
	markCallSiteRoots(frag, "Out@x.tsx:1:1")
	got := map[string]string{}
	jsxsrc.Walk(frag, func(n any, _ []any) bool {
		if e, ok := n.(*ast.JSXElement); ok {
			for _, a := range e.Opening.Attributes {
				if a.Name == jsxsrc.AttrComp {
					got[e.Opening.Name] = a.Value.(*ast.Literal).Value
				}
			}
		}
		return true
	})
	if got["span"] != "Out@x.tsx:1:1" || got["Row"] != "" {
		t.Errorf("marks = %v", got)
	}
	markCallSiteRoots(&ast.ConditionalExpr{Consequent: jsxsrc.Elements(prog)[0].El}, "Top@y.tsx:2:2")
	if v := jsxsrc.Elements(prog)[0].El.Opening.Attributes[0].Value.(*ast.Literal).Value; v != "Top@y.tsx:2:2;In@b.tsx:1:1" {
		t.Errorf("merged = %s", v)
	}
}
