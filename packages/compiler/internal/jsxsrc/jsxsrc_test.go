package jsxsrc

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/tsstrip"
)

const sample = `import { Card } from "./Card";
export default function Page({ items, ok }: { items: string[]; ok: boolean }) {
  return (
    <main class="m">
      <Card title="x" />
      <ul>{items.map((i) => <li key={i}><b>{i}</b></li>)}</ul>
      {ok ? <p>yes</p> : <>no<span>!</span></>}
      {items.map((i) => { if (i) return ok && <em>{i}</em>; return <i />; })}
      <title>t</title>
    </main>
  );
}
`

func TestElementsDyn(t *testing.T) {
	t.Parallel()
	prog, errs := Parse("p.tsx", sample)
	if len(errs) > 0 {
		t.Fatal(errs)
	}
	got := map[string]string{}
	for _, e := range Elements(prog) {
		got[e.El.Opening.Name] = e.DynValue()
	}
	want := map[string]string{"main": "", "Card": "", "ul": "", "li": "map", "b": "", "p": "cond", "span": "cond", "em": "map cond", "i": "map", "title": ""}
	for k, v := range want {
		if got[k] != v {
			t.Errorf("%s: dyn %q, want %q", k, got[k], v)
		}
	}
}

func TestAnnotate(t *testing.T) {
	t.Parallel()
	prog, errs := tsstrip.Parse("src/pages/p.tsx", sample, tsstrip.Options{})
	if len(errs) > 0 {
		t.Fatal(errs)
	}
	Annotate(prog, "src/pages/p.tsx")
	Annotate(prog, "src/pages/p.tsx") // idempotent
	attrs := map[string][]string{}
	for _, e := range Elements(prog) {
		var list []string
		for _, a := range e.El.Opening.Attributes {
			if strings.HasPrefix(a.Name, "data-krate-") {
				list = append(list, a.Name+"="+a.Value.(*ast.Literal).Value)
			}
		}
		attrs[e.El.Opening.Name] = list
		if e.El.Src == "" {
			t.Errorf("%s has no Src", e.El.Opening.Name)
		}
	}
	if got := strings.Join(attrs["main"], " "); got != "data-krate-src=src/pages/p.tsx:4:5" {
		t.Errorf("main: %s", got)
	}
	if got := strings.Join(attrs["li"], " "); got != "data-krate-src=src/pages/p.tsx:6:29 data-krate-dyn=map" {
		t.Errorf("li: %s", got)
	}
	if len(attrs["Card"]) != 0 || len(attrs["title"]) != 0 {
		t.Errorf("component or head element marked: %v %v", attrs["Card"], attrs["title"])
	}
}

func TestInjectSource(t *testing.T) {
	t.Parallel()
	src := "export const A = () => <div\r\n  class=\"a\">{[1].map(n => <i>{n}</i>)}<br/><Card /></div>;\r\n"
	got := InjectSource("src/a.tsx", src, `src/a"b.tsx`)
	want := "export const A = () => <div data-krate-src=\"src/a&quot;b.tsx:1:24\"\r\n  class=\"a\">{[1].map(n => <i data-krate-src=\"src/a&quot;b.tsx:2:27\" data-krate-dyn=\"map\">{n}</i>)}<br data-krate-src=\"src/a&quot;b.tsx:2:39\"/><Card /></div>;\r\n"
	if got != want {
		t.Errorf("got\n%q\nwant\n%q", got, want)
	}
	if bad := "const a = <div>;"; InjectSource("a.tsx", bad, "a.tsx") != bad {
		t.Error("an unparsable file changed")
	}
}

func TestRelPath(t *testing.T) {
	t.Parallel()
	// Absolute paths come from the OS (a drive letter on Windows).
	base := t.TempDir()
	root := filepath.Join(base, "p")
	abs := func(parts ...string) string { return filepath.Join(append([]string{base}, parts...)...) }
	for _, c := range []struct {
		abs, want string
		ok        bool
	}{
		{abs("p", "src", "a.tsx"), "src/a.tsx", true},
		{"src/b.tsx", "src/b.tsx", true},
		{abs("p", "node_modules", "x", "a.tsx"), "", false},
		{abs("p", "packages", "ui", "node_modules", "x", "a.tsx"), "", false},
		{abs("q", "a.tsx"), "", false},
	} {
		got, ok := RelPath(root, c.abs)
		if got != c.want || ok != c.ok {
			t.Errorf("%s: %q %v", c.abs, got, ok)
		}
	}
}

// TestRelPathThroughSymlink accepts a file whose path resolves through a
// symlinked root, as on macOS where temp dirs under /var are /private/var.
func TestRelPathThroughSymlink(t *testing.T) {
	root := t.TempDir()
	if err := os.MkdirAll(filepath.Join(root, "src"), 0o755); err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(root, "src", "a.tsx")
	if err := os.WriteFile(file, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(t.TempDir(), "proj")
	if err := os.Symlink(root, link); err != nil {
		t.Skipf("symlinks unavailable: %v", err)
	}
	if rel, ok := RelPath(link, file); !ok || rel != "src/a.tsx" {
		t.Fatalf("RelPath(link, real file) = %q, %v", rel, ok)
	}
	if rel, ok := RelPath(root, filepath.Join(link, "src", "a.tsx")); !ok || rel != "src/a.tsx" {
		t.Fatalf("RelPath(real, linked file) = %q, %v", rel, ok)
	}
	if _, ok := RelPath(link, filepath.Join(t.TempDir(), "b.tsx")); ok {
		t.Fatal("a file outside the root was accepted")
	}
}
