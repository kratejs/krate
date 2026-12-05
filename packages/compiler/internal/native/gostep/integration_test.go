//go:build !windows

package gostep

import (
	"bytes"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// fakeGo installs a `go` shell script on PATH that sleeps and prints like the
// real command's slow first-run steps.
func fakeGo(t *testing.T, mod string) {
	t.Helper()
	dir := t.TempDir()
	script := `#!/bin/sh
case "$1" in
env)
  echo '{"GOVERSION":"go1.24.0","GOMODCACHE":"` + mod + `","GOENV":"off","GOOS":"linux","GOARCH":"amd64"}'
  ;;
list)
  echo "go: downloading go1.26.1 (linux/amd64)" >&2
  sleep 1.2
  echo example.com/app
  ;;
mod)
  for m in a b c; do echo "go: downloading example.com/$m v1.0.0" >&2; done
  sleep 1.2
  ;;
build)
  echo example.com/dep
  echo example.com/app
  sleep 1.2
  echo "./main.go:1:1: boom" >&2
  exit 2
  ;;
esac
`
	if err := os.WriteFile(filepath.Join(dir, "go"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
}

func TestPreflightWithFakeGo(t *testing.T) {
	root := t.TempDir()
	mod := t.TempDir() // an empty module cache
	if err := os.WriteFile(filepath.Join(root, "go.mod"),
		[]byte("module app\n\ngo 1.26.1\n\nrequire example.com/native v1.2.3\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	fakeGo(t, mod)
	var out bytes.Buffer
	defer Configure(&Config{W: &out, Interval: 50 * time.Millisecond, MinDone: time.Second})()
	f := Preflight(Options{Root: root, Env: os.Environ(), ModulePath: "example.com/native"})
	if f != nil {
		t.Fatalf("unexpected failure: %+v", f)
	}
	got := out.String()
	for _, want := range []string{
		"  > Go toolchain (Downloading Go 1.26.1 (first run only))\n",
		"  > Go modules (Downloading the app's Go dependencies (first run only))\n",
		"    done in 1s (3 modules)\n",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q in:\n%s", want, got)
		}
	}
	if strings.ContainsAny(got, "\x1b\r") {
		t.Errorf("control characters in plain output: %q", got)
	}
}

func TestPreflightSkipsWarmCaches(t *testing.T) {
	root := t.TempDir()
	mod := t.TempDir()
	if err := os.MkdirAll(filepath.Join(mod, "example.com", "native@v1.2.3"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(toolchainDir(mod, "1.26.1", "linux", "amd64"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "go.mod"),
		[]byte("module app\n\ngo 1.26.1\n\nrequire example.com/native v1.2.3\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	fakeGo(t, mod)
	var out bytes.Buffer
	defer Configure(&Config{W: &out})()
	if f := Preflight(Options{Root: root, Env: os.Environ(), ModulePath: "example.com/native"}); f != nil {
		t.Fatalf("unexpected failure: %+v", f)
	}
	if out.Len() != 0 {
		t.Errorf("warm caches printed %q", out.String())
	}
}

func TestPreflightMissingGo(t *testing.T) {
	t.Setenv("PATH", t.TempDir())
	f := Preflight(Options{Root: t.TempDir(), Env: os.Environ()})
	if f == nil || f.Kind != KindMissingGo {
		t.Fatalf("got %+v", f)
	}
}

func TestRunBuildFailureAndVerbose(t *testing.T) {
	fakeGo(t, t.TempDir())
	var out bytes.Buffer
	defer Configure(&Config{W: &out, Verbose: true})()
	cmd := exec.Command("go", "build", "-v", "./x")
	stdout, _, err := Run(Step{Label: "Compiling the Go host", Doing: "compiling", Unit: "packages", Count: IsPackageLine, Merge: true}, cmd)
	if err == nil {
		t.Fatal("expected the fake build to fail")
	}
	if got := StripPackageLines(string(stdout)); got != "./main.go:1:1: boom" {
		t.Errorf("stripped output %q", got)
	}
	for _, want := range []string{"  > Compiling the Go host\n", "    $ go build -v ./x\n", "    example.com/dep\n", "    ./main.go:1:1: boom\n"} {
		if !strings.Contains(out.String(), want) {
			t.Errorf("missing %q in:\n%s", want, out.String())
		}
	}
}

func TestRunCountsPackages(t *testing.T) {
	fakeGo(t, t.TempDir())
	var out bytes.Buffer
	defer Configure(&Config{W: &out, Interval: 50 * time.Millisecond, Every: 100 * time.Millisecond})()
	cmd := exec.Command("go", "build", "-v", "./x")
	_, _, _ = Run(Step{Label: "Compiling the Go host", Doing: "compiling the Go host", Unit: "packages", Count: IsPackageLine, Merge: true}, cmd)
	if !strings.Contains(out.String(), "still compiling the Go host, ") || !strings.Contains(out.String(), "(2 packages so far)") {
		t.Errorf("no periodic line with a count:\n%s", out.String())
	}
}
