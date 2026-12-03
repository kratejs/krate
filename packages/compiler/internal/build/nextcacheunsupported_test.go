package build

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func TestFindUnsupportedNextCache(t *testing.T) {
	src := "import { revalidateTag, cacheLife as life, type cacheTag } from \"next/cache\";\nimport { cookies } from 'next/headers';\n"
	got := findUnsupportedNextCache(src)
	if len(got) != 2 || got[0].name != "cacheLife" || got[1].name != "cacheTag" {
		t.Fatalf("findings = %+v", got)
	}
	if got[0].line != 1 || got[0].col != strings.Index(src, "cacheLife")+1 {
		t.Errorf("position = %d:%d", got[0].line, got[0].col)
	}
	if fs := findUnsupportedNextCache("import { revalidatePath, unstable_cache } from \"next/cache\";"); len(fs) != 0 {
		t.Errorf("supported imports flagged: %+v", fs)
	}
}

func TestCheckNextCache(t *testing.T) {
	root := t.TempDir()
	write := func(rel, body string) {
		p := filepath.Join(root, rel)
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	write("src/pages/index.tsx", "import { cacheLife } from \"next/cache\";\nexport default function Page() { cacheLife(\"days\"); return <main /> }\n")
	write("src/Widget.tsx", "async function Widget() {\n  \"use cache\";\n  return <p />;\n}\nexport default Widget;\n")
	write("node_modules/dep/index.js", "import { cacheLife } from \"next/cache\";\n")

	var warn bytes.Buffer
	b := &Builder{Root: root, Cfg: &config.Config{OutDir: filepath.Join(root, "dist")}}
	b.SetStderr(&warn)
	err := b.checkNextCache()
	if err == nil {
		t.Fatal("expected an error for the cacheLife import")
	}
	msg := err.Error()
	for _, want := range []string{"src/pages/index.tsx", "cacheLife", "KR8605"} {
		if !strings.Contains(msg, want) {
			t.Errorf("error %q lacks %q", msg, want)
		}
	}
	if strings.Contains(msg, "node_modules") {
		t.Errorf("node_modules scanned: %q", msg)
	}
	if w := warn.String(); !strings.Contains(w, "src/Widget.tsx:2") || !strings.Contains(w, "use cache") {
		t.Errorf("warning = %q", w)
	}
}
