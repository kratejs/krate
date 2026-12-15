package build

import (
	"os"
	"path/filepath"
	"testing"
)

func TestRecoverInterruptedPageWrites(t *testing.T) {
	root := t.TempDir()
	a := newBuildDiskCache(root, "test", true)
	writeFileRel(t, a.dir, "page-index.json", "{}")
	if !a.beginPageWrite() {
		t.Skip("cache lock unavailable")
	}
	defer a.finishPages()
	abandoned := []string{".page-index.json.tmp123", "pages/." + cacheDigest([]byte("one")) + ".json.tmp42", "css/." + cacheDigest([]byte("two")) + ".css.tmp12345"}
	preserve := []string{"pages/.other.json.tmp123", "pages/." + cacheDigest([]byte("three")) + ".json.tmpbad", ".page-index.json.tmp", "other/.page-index.json.tmp1"}
	for _, name := range append(abandoned, preserve...) {
		writeFileRel(t, a.dir, name, "temp")
	}
	b := newBuildDiskCache(root, "test", true)
	if b.beginPageWrite() {
		b.finishPages()
		t.Fatal("concurrent writer obtained lock")
	}
	for _, name := range abandoned {
		if _, err := os.Stat(filepath.Join(a.dir, name)); err != nil {
			t.Fatal(err)
		}
	}
	a.finishPages()
	c := newBuildDiskCache(root, "test", true)
	if !c.beginPageWrite() {
		t.Fatal("recovery failed to obtain lock")
	}
	defer c.finishPages()
	for _, name := range abandoned {
		if _, err := os.Stat(filepath.Join(a.dir, name)); !os.IsNotExist(err) {
			t.Errorf("orphan %q: %v", name, err)
		}
	}
	for _, name := range preserve {
		if _, err := os.Stat(filepath.Join(a.dir, name)); err != nil {
			t.Fatal(err)
		}
	}
}

func TestRecoverInterruptedOutputStage(t *testing.T) {
	if !hasUnixPerms {
		t.Skip("staging disabled on Windows")
	}
	root := t.TempDir()
	cache := filepath.Join(root, ".krate/cache")
	writeFileRel(t, cache, "previous-v2-123/output/old", "old")
	writeFileRel(t, cache, "previous-manual/output/keep", "keep")
	out := filepath.Join(root, "dist")
	lock, err := os.Open(cache)
	if err != nil {
		t.Fatal(err)
	}
	if !lockPageCache(lock) {
		lock.Close()
		t.Skip("no directory locks")
	}
	_, finish := stagePreviousOutput(root, out, "")
	if err := finish(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(cache, "previous-v2-123/output/old")); err != nil {
		t.Fatal("active stage removed")
	}
	unlockPageCache(lock)
	_, finish = stagePreviousOutput(root, out, "")
	if err := finish(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(cache, "previous-v2-123")); !os.IsNotExist(err) {
		t.Fatal("orphan remains")
	}
	if _, err := os.Stat(filepath.Join(cache, "previous-manual/output/keep")); err != nil {
		t.Fatal(err)
	}
}
