package build

import (
	"strings"
	"testing"
)

func TestKeyContextCallsRenamedImport(t *testing.T) {
	src := `import{createContext as e,useContext as r}from"react";const g=e(void 0);function w({children:e}){return e(r(g))}export{g};`
	out, ok := keyContextCalls("7", src)
	if !ok {
		t.Fatalf("no call keyed:\n%s", out)
	}
	if !strings.Contains(out, "const g=__krateKeyContext(7, 0, e)(void 0)") {
		t.Errorf("the renamed top-level call is not keyed:\n%s", out)
	}
	if strings.Contains(out, "__krateKeyContext(7, 1") || !strings.Contains(out, "return e(r(g))") {
		t.Errorf("a call of the name inside a function must stay as it is:\n%s", out)
	}
	plain, _ := keyContextCalls("7", `import { createContext } from "react"; const C = React.createContext(1); const D = createContext(2); obj.e(3);`)
	if !strings.Contains(plain, "__krateKeyContext(7, 0, React.createContext)(1)") || !strings.Contains(plain, "__krateKeyContext(7, 1, createContext)(2)") || !strings.Contains(plain, "obj.e(3)") {
		t.Errorf("plain calls:\n%s", plain)
	}
}
