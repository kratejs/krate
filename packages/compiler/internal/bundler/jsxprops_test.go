package bundler

import (
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/jsvalue"
)

// esbuild lowers `{ ...a, b: 1 }` in precompiled packages to spread helper
// calls; jsx() props written that way read as the object literal.
func TestJSXPropsFromSpreadHelpers(t *testing.T) {
	t.Parallel()
	cases := []struct {
		src  string
		ok   bool
		want []string // "...name" for a spread, else the key
	}{
		{`{ a: 1 }`, true, []string{"a"}},
		{`__spreadValues({}, props)`, true, []string{"...props"}},
		{`__spreadProps(__spreadValues({ id: "x" }, rest), { b: 2 })`, true, []string{"id", "...rest", "b"}},
		{`__spreadValues2({}, a, { c: 3 })`, true, []string{"...a", "c"}},
		{`__spreadValues(target, props)`, false, nil},
		{`__spreadValues({}, ...list)`, false, nil},
		{`merge({}, props)`, false, nil},
	}
	for _, tc := range cases {
		expr := jsvalue.ParseExprSource("(" + tc.src + ")")
		if p, ok := expr.(*ast.ParenExpr); ok {
			expr = p.Expr
		}
		obj, ok := jsxPropsObject(expr)
		if ok != tc.ok {
			t.Errorf("%s: ok = %v", tc.src, ok)
			continue
		}
		if !ok {
			continue
		}
		var got []string
		for _, p := range obj.Properties {
			if p.Spread {
				id, _ := p.Value.(*ast.Identifier)
				name := "?"
				if id != nil {
					name = id.Name
				}
				got = append(got, "..."+name)
			} else {
				got = append(got, p.Key)
			}
		}
		if len(got) != len(tc.want) {
			t.Errorf("%s: props %v, want %v", tc.src, got, tc.want)
			continue
		}
		for i := range got {
			if got[i] != tc.want[i] {
				t.Errorf("%s: props %v, want %v", tc.src, got, tc.want)
				break
			}
		}
	}
}
