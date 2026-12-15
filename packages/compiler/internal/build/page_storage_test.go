package build

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestPageCacheSharesStylesAndPreservesUnchangedBodies(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	fresh := func() *buildDiskCache { return newBuildDiskCache(root, "", true) }
	c := fresh()
	css := strings.Repeat(".shared { color: red; }\n", 512)
	for _, name := range []string{"article", "archive"} {
		c.save(name, &diskPageEntry{Key: "first", HTML: name, HasCSS: true, CSS: css})
	}
	c.finishPages()
	path := c.entryPath("archive")
	body, err := os.ReadFile(path)
	if err != nil || bytes.Contains(body, []byte(".shared")) || !bytes.Contains(body, []byte("CSSRef")) {
		t.Fatalf("shared stylesheet should only be referenced by the page, err=%v", err)
	}
	files, err := os.ReadDir(filepath.Join(c.dir, "css"))
	if err != nil || len(files) != 1 || files[0].Name() != cacheDigest([]byte(css))+".css" {
		t.Fatalf("shared sheet files %v, err=%v", files, err)
	}
	// A different input key still needs to validate against the new build.
	// Only the result whose bytes changed should be rewritten.
	stamp := time.Unix(1_600_000_000, 0)
	if err := os.Chtimes(path, stamp, stamp); err != nil {
		t.Fatal(err)
	}
	c = fresh()
	for _, name := range []string{"article", "archive"} {
		e, ok := c.load(name)
		if !ok || e.Key != "first" || e.CSS != css || e.HTML != name {
			t.Fatalf("bad replay for %q", name)
		}
		e.Key = "second"
		if name == "article" {
			e.HTML = "new"
		}
		c.save(name, e)
	}
	c.finishPages()
	if info, err := os.Stat(path); err != nil || !info.ModTime().Equal(stamp) {
		t.Errorf("unchanged archive was rewritten: %v %v", info, err)
	}
	c = fresh()
	for name, want := range map[string]string{"article": "new", "archive": "archive"} {
		if e, ok := c.load(name); !ok || e.Key != "second" || e.HTML != want || e.CSS != css {
			t.Errorf("bad replay of %q after key change", name)
		}
	}
}

func TestPageCacheRejectsBrokenOrMismatchedPayloads(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	fresh := func() *buildDiskCache { return newBuildDiskCache(root, "", true) }
	c := fresh()
	e := &diskPageEntry{Key: "first", HTML: "original", CSS: strings.Repeat("a", sharedSheetThreshold)}
	c.save("page", e)
	c.finishPages()
	blob := filepath.Join(c.dir, "css", cacheDigest([]byte(e.CSS))+".css")
	for _, action := range []string{"truncate", "remove", "swap", "index"} {
		switch action {
		case "truncate":
			if err := os.WriteFile(blob, []byte("bad"), 0644); err != nil {
				t.Fatal(err)
			}
		case "remove":
			if err := os.Remove(blob); err != nil {
				t.Fatal(err)
			}
		case "swap":
			// Model another writer publishing new bytes before its index.
			other := fresh()
			other.save("page", &diskPageEntry{Key: "second", HTML: "unpublished"})
			other.dirty = false // interrupted before the index was published
			other.finishPages()
		case "index":
			if err := os.WriteFile(filepath.Join(c.dir, "page-index.json"), []byte("{"), 0644); err != nil {
				t.Fatal(err)
			}
		}
		c = fresh()
		if _, ok := c.load("page"); ok {
			t.Fatalf("replayed stale page after %s", action)
		}
		c.save("page", e)
		c.finishPages()
		if got, ok := fresh().load("page"); !ok || got.HTML != e.HTML || got.CSS != e.CSS {
			t.Fatalf("failed to repair cache after %s", action)
		}
	}
	if _, ok := c.loadSheet("../outside"); ok {
		t.Fatal("accepted a non-digest reference")
	}
}

func TestPageCacheConcurrentWriters(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	const workers = 6
	var wg sync.WaitGroup
	for i := range workers {
		wg.Add(1)
		go func() {
			defer wg.Done()
			c := newBuildDiskCache(root, "", true)
			for turn := range 4 {
				key := strings.Repeat("x", i+turn+1)
				c.save("shared", &diskPageEntry{Key: key, HTML: key, CSS: strings.Repeat(key, sharedSheetThreshold)})
				c.finishPages()
				if got, ok := c.load("shared"); ok && (got.Key != got.HTML || got.CSS != strings.Repeat(got.Key, sharedSheetThreshold)) {
					t.Error("replayed another writer's page under the wrong key")
					return
				}
			}
		}()
	}
	wg.Wait()
	c := newBuildDiskCache(root, "", true)
	c.save("shared", &diskPageEntry{Key: "last", CSS: "small"})
	c.prunePages()
	c.finishPages()
	if got, ok := c.load("shared"); !ok || got.CSS != "small" || got.CSSRef != "" {
		t.Error("small stylesheet should remain inline")
	}
	if files, err := os.ReadDir(filepath.Join(c.dir, "css")); err != nil || len(files) != 0 {
		t.Errorf("unreferenced sheets survived full-build cleanup: %v %v", files, err)
	}
}

func TestPageCacheRetiresKeysOnlyAfterSuccessfulFullBuild(t *testing.T) {
	b, root := scProject(t, map[string]string{
		"src/pages/index.tsx":   devPage("home"),
		"src/pages/archive.tsx": devPage("archive"),
	})
	b.DevMode = true
	b.diskCache.enabled = true
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	home := filepath.Join(root, "src/pages/index.tsx")
	archive := filepath.Join(root, "src/pages/archive.tsx")
	hasPage := func(path string) bool {
		_, ok := newBuildDiskCache(root, "", true).load(path)
		return ok
	}
	if err := os.Remove(archive); err != nil {
		t.Fatal(err)
	}
	writePage(t, root, "index.tsx", devPage("new home"))
	if _, err := b.BuildPages([]string{home}); err != nil {
		t.Fatal(err)
	}
	if !hasPage(archive) {
		t.Fatal("partial rebuild dropped a page it did not visit")
	}
	writePage(t, root, "index.tsx", `import "./missing.css"; export default function Home(){return <main/>}`)
	if err := b.BuildAll(); err == nil {
		t.Fatal("expected missing stylesheet to fail the build")
	}
	if !hasPage(archive) {
		t.Fatal("failed full build dropped a page it did not visit")
	}
	writePage(t, root, "index.tsx", devPage("new home"))
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Lstat(b.diskCache.entryPath(archive)); !os.IsNotExist(err) {
		t.Fatalf("retired page body survived a full build: %v", err)
	}
	if hasPage(archive) || !hasPage(home) {
		t.Fatal("full build should retain only the live page")
	}
}

func TestPageCacheLargeSheetReplacement(t *testing.T) {
	// Editors can atomically replace a file without changing its size or mtime.
	// Both the disk page cache and in-memory bundler must see the new bytes.
	css := func(color string) string {
		return "main { color: " + color + "; }/*" + strings.Repeat("a", 550000) + "*/"
	}
	for _, mode := range []string{"direct", "imported"} {
		t.Run(mode, func(t *testing.T) {
			files := map[string]string{
				"src/pages/index.tsx": `import "./big.css"; export default function Home(){return <main>Hello</main>}`,
				"src/pages/big.css":   css("red"),
			}
			if mode == "imported" {
				files["src/pages/index.tsx"] = strings.Replace(files["src/pages/index.tsx"], "big.css", "main.css", 1)
				files["src/pages/main.css"] = `@import "./big.css";`
			}
			b, root := scProject(t, files)
			b.DevMode = true
			b.diskCache.enabled = true
			build := func(color string) {
				t.Helper()
				if err := b.BuildAll(); err != nil {
					t.Fatal(err)
				}
				files, err := filepath.Glob(filepath.Join(b.Cfg.OutDir, "*.css"))
				if err != nil {
					t.Fatal(err)
				}
				for _, path := range files {
					data, err := os.ReadFile(path)
					if err != nil {
						t.Fatal(err)
					}
					if bytes.Contains(data, []byte(color)) {
						return
					}
				}
				t.Fatalf("missing %q in emitted stylesheet", color)
			}
			build("red")
			path := filepath.Join(root, "src/pages/big.css")
			before, err := os.Stat(path)
			if err != nil {
				t.Fatal(err)
			}
			tmp := path + ".tmp"
			if err := os.WriteFile(tmp, []byte(css("tan")), 0644); err != nil {
				t.Fatal(err)
			}
			if err := os.Chtimes(tmp, before.ModTime(), before.ModTime()); err != nil {
				t.Fatal(err)
			}
			if err := os.Rename(tmp, path); err != nil {
				t.Fatal(err)
			}
			build("tan")
		})
	}
}

func TestPageCachePruneRespectsWritersAndOtherFiles(t *testing.T) {
	root := t.TempDir()
	fresh := func() *buildDiskCache { return newBuildDiskCache(root, "", true) }
	c := fresh()
	c.save("previous", &diskPageEntry{Key: "first", HTML: "original"})
	c.finishPages()
	stale := fresh()
	if _, ok := stale.load("previous"); !ok {
		t.Fatal("no previous page")
	}
	c.save("new", &diskPageEntry{Key: "two", HTML: "current", CSS: strings.Repeat("a", sharedSheetThreshold)})
	during := fresh()
	during.prunePages()
	during.finishPages()
	if _, ok := fresh().load("previous"); !ok {
		t.Fatal("competing build removed previous index")
	}
	c.finishPages()
	stale.prunePages()
	stale.finishPages()
	if e, ok := fresh().load("new"); !ok || e.HTML != "current" {
		t.Fatal("stale build removed another writer's page")
	}
	other := c.entryPath("other")
	previous := c.entryPath("previous")
	for _, p := range []string{other, previous} {
		if err := os.WriteFile(p, []byte("foreign"), 0644); err != nil {
			t.Fatal(err)
		}
	}
	c.prunePages()
	c.finishPages()
	for _, p := range []string{other, previous} {
		if data, err := os.ReadFile(p); err != nil || string(data) != "foreign" {
			t.Fatalf("unexpected removal of %q", p)
		}
	}
	if _, err := os.Stat(c.entryPath("new")); !os.IsNotExist(err) {
		t.Fatalf("unused page body not removed: %v", err)
	}
	for i := 0; i < 25; i++ {
		c.save(strings.Repeat("x", i+1), &diskPageEntry{Key: "key", HTML: "body"})
		c.prunePages()
		c.finishPages()
		if pages, err := os.ReadDir(c.pagesDir); err != nil || len(pages) != 3 {
			t.Fatalf("cycle %d retained %d files: %v", i, len(pages), err)
		}
	}
}

func TestPageCacheMixedInputsExpire(t *testing.T) {
	c := newBuildDiskCache(t.TempDir(), "", true)
	for _, s := range []string{"old", "new", "new"} {
		c.recordInputs(map[string]string{"a": s})
	}
	if c.matchesInputs([]string{"a"}, []string{"new"}) {
		t.Fatal("cached a mixed bundle")
	}
	c.finishPages()
	c.recordInputs(map[string]string{"a": "new"})
	if !c.matchesInputs([]string{"a"}, []string{"new"}) {
		t.Fatal("mixed inputs carried over to next build")
	}
}
