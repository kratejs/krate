package parser

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/lexer"
)

func TestJSXOffsets(t *testing.T) {
	src := "const a = (\r\n  <div\r\n    class=\"x\" {...p}>\r\n    hi &amp; there{/* c */}{n}\r\n    <Sel v />\r\n  </div>);\r\n"
	p := New(lexer.ForFile("a.tsx", src).Tokenize())
	prog := p.ParseProgram()
	var el *ast.JSXElement
	for i := 0; i < len(src); i++ {
		if strings.HasPrefix(src[i:], "<div") {
			el = findJSXAt(prog, i)
			break
		}
	}
	if el == nil {
		t.Fatalf("no element; errors %v", p.Errors())
	}
	if got := src[el.Position.Offset:el.End]; !strings.HasPrefix(got, "<div") || !strings.HasSuffix(got, "</div>") {
		t.Errorf("element range %q", got)
	}
	if got := src[el.Position.Offset:el.Opening.NameEnd]; got != "<div" {
		t.Errorf("name range %q", got)
	}
	if got := src[el.Opening.End-1 : el.Opening.End]; got != ">" {
		t.Errorf("opening end %q", got)
	}
	if got := src[el.Closing.Offset:el.End]; got != "</div>" {
		t.Errorf("closing range %q", got)
	}
	a0, a1 := el.Opening.Attributes[0], el.Opening.Attributes[1]
	if got := src[a0.Position.Offset:a0.End]; got != `class="x"` {
		t.Errorf("attr range %q", got)
	}
	if got := src[a1.Position.Offset:a1.End]; got != `{...p}` {
		t.Errorf("spread range %q", got)
	}
	var texts, exprs []string
	for _, c := range el.Children {
		switch v := c.(type) {
		case *ast.JSXText:
			texts = append(texts, src[v.Start:v.End])
		case *ast.JSXExprContainer:
			exprs = append(exprs, src[v.Start:v.End])
		}
	}
	if len(texts) == 0 || !strings.Contains(texts[0], "hi &amp; there") {
		t.Errorf("texts %q", texts)
	}
	if len(exprs) != 1 || exprs[0] != "{n}" {
		t.Errorf("containers %q", exprs)
	}
}

func findJSXAt(prog *ast.Program, off int) *ast.JSXElement {
	var found *ast.JSXElement
	var visit func(e ast.Expr)
	visit = func(e ast.Expr) {
		switch v := e.(type) {
		case *ast.JSXElement:
			if v.Position.Offset == off {
				found = v
			}
		case *ast.ParenExpr:
			visit(v.Expr)
		}
	}
	for _, st := range prog.Body {
		if vs, ok := st.(*ast.VarStmt); ok {
			for _, d := range vs.Decls {
				visit(d.Init)
			}
		}
	}
	return found
}
