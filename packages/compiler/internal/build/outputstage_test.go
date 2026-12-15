package build

import (
	"os"
	"path/filepath"
	"testing"
)

func TestStagePreviousOutput(t *testing.T) {
	if !hasUnixPerms {
		t.Skip("staging disabled on Windows")
	}
	for _, assets := range []bool{false, true} {
		root := t.TempDir()
		cache, dist, public := filepath.Join(root, ".krate", "cache"), filepath.Join(root, "dist"), filepath.Join(root, "public")
		writeFileRel(t, cache, "keep", "cache data")
		writeFileRel(t, dist, "retired/index.html", "old")
		if assets {
			writeFileRel(t, public, "keep.txt", "same")
		}
		old, finish := stagePreviousOutput(root, dist, public)
		if (old != "") != assets {
			t.Fatalf("previous = %q with public inputs %t", old, assets)
		}
		if _, err := os.Lstat(dist); !os.IsNotExist(err) {
			t.Fatalf("previous tree visible: %v", err)
		}
		writeFileRel(t, dist, "index.html", "new")
		if err := finish(); err != nil {
			t.Fatal(err)
		}
		files, err := os.ReadDir(cache)
		if err != nil || len(files) != 1 || files[0].Name() != "keep" {
			t.Fatalf("unexpected cache contents %v, %v", files, err)
		}
		if data, err := os.ReadFile(filepath.Join(dist, "index.html")); err != nil || string(data) != "new" {
			t.Fatalf("new output lost: %v", err)
		}
	}
}

func TestStagePreviousOutputSkipsLinkedTrees(t *testing.T) {
	root := t.TempDir()
	cache, dist := filepath.Join(root, ".krate", "cache"), filepath.Join(root, "dist")
	external := t.TempDir()
	writeFileRel(t, external, "keep", "external")
	if err := os.MkdirAll(cache, 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(external, dist); err != nil {
		t.Skip(err)
	}
	old, finish := stagePreviousOutput(root, dist, "")
	if err := finish(); old != "" || err != nil {
		t.Fatalf("unexpected staging %q %v", old, err)
	}
	if info, err := os.Lstat(dist); err != nil || info.Mode()&os.ModeSymlink == 0 {
		t.Fatalf("changed link: %v", err)
	}
	if err := os.Remove(dist); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(cache); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(external, cache); err != nil {
		t.Fatal(err)
	}
	writeFileRel(t, dist, "keep", "output")
	old, finish = stagePreviousOutput(root, dist, "")
	if err := finish(); old != "" || err != nil {
		t.Fatalf("unexpected staging %q %v", old, err)
	}
	if _, err := os.Stat(filepath.Join(dist, "keep")); err != nil {
		t.Fatal(err)
	}
}

// A failed build must retire the old tree just like a successful build.
// Retrying must see the current inputs even when the failed output is partial.
func TestStagePreviousOutputFailureAndRetry(t *testing.T) {
	const page = "src/pages/index.tsx"
	const valid = "export default function Home(){return <main>ok</main>}"
	b, root := scProject(t, map[string]string{
		page:                 valid,
		"public/keep.txt":    "original",
		"public/retired.txt": "retired",
	})
	b.Cfg.PublicDir = filepath.Join(root, "public")
	build := func() error {
		next := New(root, b.Cfg)
		next.diskCache.enabled = true
		err := next.BuildAll()
		if files, globErr := filepath.Glob(filepath.Join(root, ".krate", "cache", "previous-*")); globErr != nil || len(files) != 0 {
			t.Fatalf("remaining staging directories %v (%v)", files, globErr)
		}
		return err
	}
	if err := build(); err != nil {
		t.Fatal(err)
	}
	if got := readOut(t, b.Cfg.OutDir, "retired.txt"); got != "retired" {
		t.Fatalf("initial public content = %q", got)
	}
	if err := os.Remove(filepath.Join(root, "public", "retired.txt")); err != nil {
		t.Fatal(err)
	}
	writeFileRel(t, root, page, "export default function Home(){return <main>")
	if err := build(); err == nil {
		t.Fatal("expected invalid page to fail")
	}
	writeFileRel(t, root, page, valid)
	writeFileRel(t, root, "public/keep.txt", "repaired")
	if err := build(); err != nil {
		t.Fatal(err)
	}
	if got := readOut(t, b.Cfg.OutDir, "keep.txt"); got != "repaired" {
		t.Fatalf("retry content = %q", got)
	}
	if _, err := os.Lstat(filepath.Join(b.Cfg.OutDir, "retired.txt")); !os.IsNotExist(err) {
		t.Fatalf("stale public file after retry: %v", err)
	}
}
