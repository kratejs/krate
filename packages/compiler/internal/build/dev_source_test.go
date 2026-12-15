package build

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/fsnotify/fsnotify"
)

func TestDevWatchMissedSourceReplacements(t *testing.T) {
	b, hub := startupProject(t)
	ready := make(chan struct{})
	b.DevOnWatching = func() { close(ready) }
	ctx, cancel := context.WithCancel(t.Context())
	b.SetContext(ctx)
	done := make(chan error, 1)
	watcher, err := fsnotify.NewWatcher()
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	go func() {
		done <- watchProject(b, 20*time.Millisecond, hub, func() (*fsnotify.Watcher, error) { return watcher, nil })
	}()
	defer func() {
		cancel()
		if err := <-done; err != nil {
			t.Error(err)
		}
	}()
	select {
	case <-ready:
	case <-time.After(5 * time.Second):
		t.Fatal("watcher did not start")
	}
	path := filepath.Join(b.Cfg.PagesDir, "index.tsx")
	expect := func(marker string) {
		t.Helper()
		waitUntilTrue(t, 5*time.Second, marker, func() bool {
			body, err := os.ReadFile(filepath.Join(b.Cfg.OutDir, "index.html"))
			return err == nil && strings.Contains(string(body), marker)
		})
	}
	writePage(t, b.Root, "index.tsx", devPage("before-edit"))
	expect("before-edit")
	// Simulate an editor replacement that detached the native watch.
	if err := watcher.Remove(b.Cfg.PagesDir); err != nil {
		t.Fatal(err)
	}
	tmp := filepath.Join(b.Root, "replacement.tmp")
	if err := os.WriteFile(tmp, []byte(devPage("atomic-edit")), 0644); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(tmp, path); err != nil {
		t.Fatal(err)
	}
	expect("atomic-edit")
	overwriteWithSameMetadata(t, path, []byte(devPage("second-edit")))
	expect("second-edit")
}

func TestDevSourceRotation(t *testing.T) {
	dir := t.TempDir()
	var s devSources
	for i := range devSourceSlots + 3 {
		s.observe(filepath.Join(dir, fmt.Sprintf("%d.ts", i)))
	}
	if len(s.entries) != devSourceSlots {
		t.Fatalf("working set grew to %d", len(s.entries))
	}
	first := filepath.Join(dir, "first.ts")
	second := filepath.Join(dir, "second.ts")
	if err := os.WriteFile(first, make([]byte, devContentReadBudget), 0644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(second, []byte("x"), 0644); err != nil {
		t.Fatal(err)
	}
	s.observe(first)
	s.observe(second)
	overwriteWithSameMetadata(t, second, []byte("y"))
	if got := s.reconcile(); len(got) != 0 {
		t.Fatalf("exceeded tick budget: %v", got)
	}
	if got := s.reconcile(); len(got) != 1 || got[0] != second {
		t.Fatalf("missed change on rotation: %v", got)
	}
	s.observe(second)
	if got := s.reconcile(); len(got) != 0 {
		t.Fatalf("repeated change: %v", got)
	}
}
