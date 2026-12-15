package build

import (
	"os"
	"path/filepath"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func TestDiskCacheReplayAndInvalidation(t *testing.T) {
	t.Parallel()

	root := t.TempDir()
	const indexPage = `import { createSignal } from '@krate/runtime';
export default function Page() {
  const [n, setN] = createSignal(0);
  return <div class="p-4"><button onClick={() => setN(n() + 1)}>{n()}</button></div>;
}
`
	writeFileRel(t, root, "src/pages/index.tsx", indexPage)
	writeFileRel(t, root, "src/pages/about.tsx", `export default function About() { return <h1>About</h1>; }`)

	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = false

	snapshot := func() (map[string][]byte, *Builder) {
		b := New(root, cfg)
		// On even when the shell sets KRATE_NO_BUILD_CACHE.
		b.diskCache.enabled = true
		if err := b.BuildAll(); err != nil {
			t.Fatalf("BuildAll: %v", err)
		}
		files := map[string][]byte{}
		err := filepath.WalkDir(cfg.OutDir, func(p string, d os.DirEntry, err error) error {
			if err != nil || d.IsDir() {
				return err
			}
			rel, _ := filepath.Rel(cfg.OutDir, p)
			data, _ := os.ReadFile(p)
			files[filepath.ToSlash(rel)] = data
			return nil
		})
		if err != nil {
			t.Fatalf("walk dist: %v", err)
		}
		return files, b
	}

	fresh, _ := snapshot()
	cached, b2 := snapshot()

	if b2.diskCache == nil {
		t.Fatal("disk cache not initialised")
	}
	hits, misses := b2.diskCache.stats()
	if hits != 2 || misses != 0 {
		t.Fatalf("second build: got %d hit / %d miss, want 2 / 0", hits, misses)
	}

	if len(fresh) != len(cached) {
		t.Fatalf("file count differs: fresh=%d cached=%d", len(fresh), len(cached))
	}
	for name, want := range fresh {
		if name == "sitemap.xml" || name == ".krate/changes.json" {
			continue // lastmod is build-timestamped; the report compares builds
		}
		got, ok := cached[name]
		if !ok {
			t.Errorf("replayed build missing %s", name)
			continue
		}
		if string(got) != string(want) {
			t.Errorf("%s: replayed output differs from fresh build", name)
		}
	}

	writeFileRel(t, root, "src/pages/index.tsx", indexPage+"\n")
	_, b3 := snapshot()
	hits, misses = b3.diskCache.stats()
	if hits != 1 || misses != 1 {
		t.Fatalf("after editing index.tsx: got %d hit / %d miss, want 1 / 1", hits, misses)
	}
}

func TestDiskCacheReplayWithSourcemap(t *testing.T) {
	t.Parallel()

	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.tsx", `import { createSignal } from '@krate/runtime';
export default function Page() {
  const [n, setN] = createSignal(0);
  return <button onClick={() => setN(n() + 1)}>{n()}</button>;
}
`)

	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Sourcemap = true

	run := func() (map[string][]byte, *Builder) {
		b := New(root, cfg)
		b.diskCache.enabled = true
		if err := b.BuildAll(); err != nil {
			t.Fatalf("BuildAll: %v", err)
		}
		files := map[string][]byte{}
		_ = filepath.WalkDir(cfg.OutDir, func(p string, d os.DirEntry, err error) error {
			if err != nil || d.IsDir() {
				return err
			}
			rel, _ := filepath.Rel(cfg.OutDir, p)
			data, _ := os.ReadFile(p)
			files[filepath.ToSlash(rel)] = data
			return nil
		})
		return files, b
	}

	fresh, _ := run()
	cached, b2 := run()
	hits, misses := b2.diskCache.stats()
	if hits != 1 || misses != 0 {
		t.Fatalf("second build with sourcemap: got %d hit / %d miss, want 1 / 0", hits, misses)
	}
	foundMap := false
	for name, want := range fresh {
		if filepath.Ext(name) == ".map" {
			foundMap = true
			got, ok := cached[name]
			if !ok {
				t.Fatalf("replayed build missing sourcemap %s", name)
			}
			if string(got) != string(want) {
				t.Fatalf("replayed sourcemap %s differs from fresh build", name)
			}
		}
	}
	if !foundMap {
		t.Fatalf("expected at least one .map file in build output")
	}
}
