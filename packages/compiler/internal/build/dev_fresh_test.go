package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func TestDevFullBatchRefreshesInputs(t *testing.T) {
	root := t.TempDir()
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src/pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.PublicDir = filepath.Join(root, "public")
	cfg.Minify = false
	const template = "export default function Page() { return <h1>LABEL</h1> }"
	page := filepath.Join(cfg.PagesDir, "index.tsx")
	writeFileRel(t, root, "src/pages/index.tsx", strings.Replace(template, "LABEL", "alpha", 1))
	writeFileRel(t, root, "public/value.bin", "alpha")
	writeFileRel(t, root, "public/old.bin", "old")
	info, err := os.Stat(page)
	if err != nil {
		t.Fatal(err)
	}
	b := New(root, cfg)
	b.DevMode = true
	b.devWatching = true
	b.diskCache.enabled = true
	for _, label := range []string{"alpha", "alpha", "bravo", "delta"} {
		if label != "alpha" {
			writeFileRel(t, root, "src/pages/index.tsx", strings.Replace(template, "LABEL", label, 1))
			writeFileRel(t, root, "public/value.bin", label)
			if err := os.Chtimes(page, info.ModTime(), info.ModTime()); err != nil {
				t.Fatal(err)
			}
		}
		if label == "bravo" {
			if err := os.Remove(filepath.Join(cfg.PublicDir, "old.bin")); err != nil {
				t.Fatal(err)
			}
		}
		if err := b.BuildAll(); err != nil {
			t.Fatal(err)
		}
		if b.diskCache.perBuild {
			t.Fatal("full batch memo enabled after return")
		}
		if _, ok := b.diskCache.built.Load(page); ok {
			t.Fatal("stale digest survived full build")
		}
		if html := readOut(t, cfg.OutDir, "index.html"); !strings.Contains(html, label) {
			t.Fatalf("missing updated label %s", label)
		}
		if data := readOut(t, cfg.OutDir, "value.bin"); data != label {
			t.Fatal("stale public output")
		}
		if label != "alpha" {
			if _, err := os.Lstat(filepath.Join(cfg.OutDir, "old.bin")); !os.IsNotExist(err) {
				t.Fatal("deleted public output survived")
			}
		}
	}
}
