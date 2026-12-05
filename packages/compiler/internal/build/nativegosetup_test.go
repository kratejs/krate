package build

import (
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
	"github.com/kratejs/krate/packages/compiler/internal/native/gostep"
)

func TestPreflightDiagMissingGo(t *testing.T) {
	t.Setenv("PATH", t.TempDir())
	b := &Builder{Root: t.TempDir()}
	ds := b.nativeGoPreflight()
	if len(ds) != 1 {
		t.Fatalf("got %d diagnostics, want 1", len(ds))
	}
	d := ds[0]
	if d.Code != diag.CodeNativeNeedGo {
		t.Errorf("code %q", d.Code)
	}
	if !strings.Contains(d.Message, "go command was not found on PATH") {
		t.Errorf("message %q", d.Message)
	}
	if !strings.Contains(d.Hint, "https://go.dev/doc/install") || !strings.Contains(d.Hint, "PATH") {
		t.Errorf("hint %q", d.Hint)
	}
	if again := b.nativeGoPreflight(); again != nil {
		t.Error("preflight ran twice")
	}
}

func TestPreflightDiagToolchainAndModules(t *testing.T) {
	d := preflightDiag(&gostep.Failure{Kind: gostep.KindToolchain, Version: "1.26.1", Command: "go list -m", Output: "go: toolchain not available"})
	if !strings.Contains(d.Message, "$ go list -m") || !strings.Contains(d.Message, "toolchain not available") {
		t.Errorf("message %q", d.Message)
	}
	if !strings.Contains(d.Hint, "1.26.1") || !strings.Contains(d.Hint, "GOPROXY") {
		t.Errorf("hint %q", d.Hint)
	}
	d = preflightDiag(&gostep.Failure{Kind: gostep.KindModules, Command: "go mod download", Msg: "exit status 1"})
	if !strings.Contains(d.Message, "$ go mod download") || !strings.Contains(d.Message, "exit status 1") {
		t.Errorf("message %q", d.Message)
	}
}
