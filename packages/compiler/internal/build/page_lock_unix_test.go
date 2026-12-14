//go:build darwin || linux || freebsd || openbsd || netbsd || dragonfly

package build

import (
	"testing"

	"golang.org/x/sys/unix"
)

func TestPageCacheReleaseWhileDescriptorIsShared(t *testing.T) {
	root := t.TempDir()
	c := newBuildDiskCache(root, "", true)
	c.save("page", &diskPageEntry{Key: "first", HTML: "first"})
	if c.writer == nil {
		t.Fatal("writer did not acquire cache lock")
	}
	// Model a concurrent fork before close-on-exec drops inherited descriptors.
	dup, err := unix.Dup(int(c.writer.Fd()))
	if err != nil {
		t.Fatal(err)
	}
	defer unix.Close(dup)
	unix.CloseOnExec(dup)
	c.finishPages()
	next := newBuildDiskCache(root, "", true)
	next.save("page", &diskPageEntry{Key: "second", HTML: "second"})
	next.finishPages()
	if got, ok := newBuildDiskCache(root, "", true).load("page"); !ok || got.Key != "second" || got.HTML != "second" {
		t.Fatal("shared descriptor retained the finished build's writer lock")
	}
}
