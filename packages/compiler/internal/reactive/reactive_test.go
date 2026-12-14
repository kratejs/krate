package reactive

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/irtree"
)

func sig(signals []irtree.SignalDecl, effects, memos, extra []string) irtree.ComponentSignature {
	return irtree.ComponentSignature{
		ComponentID: "test",
		Signals:     signals,
		Effects:     effects,
		Memos:       memos,
		ExtraVars:   extra,
	}
}

func TestCircularDependency(t *testing.T) {
	g := Build([]irtree.ComponentSignature{sig(
		[]irtree.SignalDecl{{Name: "a", SetterName: "setA"}, {Name: "b", SetterName: "setB"}},
		[]string{
			"createEffect(() => setB(b() + a()))",
			"createEffect(() => setA(a() + b()))",
		},
		nil, nil,
	)})
	diags := g.Validate()
	found := false
	for _, d := range diags {
		if strings.Contains(d.Message, "circular") {
			found = true
			break
		}
	}
	if !found {
		t.Errorf("expected circular dependency diagnostic, got: %+v", diags)
	}
}

func TestScanExprForReadsBoundaries(t *testing.T) {
	g := Build([]irtree.ComponentSignature{sig(
		[]irtree.SignalDecl{
			{Name: "count", SetterName: "setCount"},
			{Name: "unused", SetterName: "setUnused"},
			{Name: "$theme", SetterName: "setTheme"},
		},
		nil, nil,
		[]string{
			"var x = mycount() + count () + $theme();",
		},
	)})
	if !g.Signals["count"].Used {
		t.Errorf("expected count to be marked used")
	}
	if !g.Signals["$theme"].Used {
		t.Errorf("expected $theme to be marked used")
	}
	if g.Signals["unused"].Used {
		t.Errorf("expected unused not to be marked used")
	}
}
