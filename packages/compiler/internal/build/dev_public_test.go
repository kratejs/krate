package build

import (
	"bytes"
	"context"
	"os"
	"path/filepath"
	"runtime"
	"testing"
	"time"

	"github.com/fsnotify/fsnotify"
	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func TestDevWatchPublicDuplicate(t *testing.T) {
	root := t.TempDir()
	writePage(t, root, "index.tsx", devPage("public"))
	cfg := config.Default()
	cfg.Resolve(root)
	UseDevOutDir(root, cfg)
	b := New(root, cfg)
	b.DevMode = true
	path := filepath.Join(b.publicDir(), "image.png")
	if err := os.MkdirAll(b.publicDir(), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("before"), 0644); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	hub := NewDevHub()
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
	events, unsubscribe := hub.Subscribe()
	defer unsubscribe()
	select {
	case watcher.Events <- fsnotify.Event{Name: path, Op: fsnotify.Write}:
	case <-time.After(5 * time.Second):
		t.Fatal("watcher did not receive delayed public event")
	}
	select {
	case ev := <-events:
		t.Fatalf("late public write triggered %s", ev.Type)
	case <-time.After(150 * time.Millisecond):
	}
	overwriteWithSameMetadata(t, path, []byte("edited"))
	timeout := time.After(5 * time.Second)
	for {
		select {
		case ev := <-events:
			if ev.Type == "reload" {
				data, err := os.ReadFile(filepath.Join(cfg.OutDir, "image.png"))
				if err != nil || string(data) != "edited" {
					t.Fatalf("output after reload = %q, %v", data, err)
				}
				return
			}
		case <-timeout:
			t.Fatal("real public edit did not reload")
		}
	}
}

func TestDevPublicMirror(t *testing.T) {
	root := t.TempDir()
	cfg := config.Default()
	cfg.Resolve(root)
	UseDevOutDir(root, cfg)
	b := New(root, cfg)
	dir := filepath.Join(b.publicDir(), "images")
	path := filepath.Join(dir, "image.png")
	out := filepath.Join(cfg.OutDir, "images", "image.png")
	if err := os.MkdirAll(dir, 0755); err != nil {
		t.Fatal(err)
	}
	sync := func(want bool, paths ...string) {
		t.Helper()
		calls := 0
		got := b.syncPublic(b.publicDir(), paths, func() { calls++ })
		if got != want || (calls == 1) != want || calls > 1 {
			t.Fatalf("sync %v: changed=%t, %d activities, want change=%t", paths, got, calls, want)
		}
	}
	data := bytes.Repeat([]byte("a"), 1<<20)
	if err := os.WriteFile(path, data, 0644); err != nil {
		t.Fatal(err)
	}
	verify := func() {
		t.Helper()
		if got, err := os.ReadFile(out); err != nil || !bytes.Equal(got, data) {
			t.Fatalf("wrong mirrored data, err=%v", err)
		}
	}
	sync(true, dir, path)
	verify()
	sync(false, dir, path)
	bad := bytes.Clone(data)
	bad[len(bad)-1] = 'b'
	overwriteWithSameMetadata(t, out, bad)
	sync(true, path)
	verify()
	if err := os.Remove(out); err != nil {
		t.Fatal(err)
	}
	sync(true, path)
	verify()
	if runtime.GOOS != "windows" {
		if err := os.Chmod(path, 0755); err != nil {
			t.Fatal(err)
		}
		sync(true, path)
		if info, err := os.Stat(out); err != nil || info.Mode().Perm() != 0755 {
			t.Fatalf("wrong mode: %v %v", info, err)
		}
		sync(false, path)
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	sync(true, path)
	if _, err := os.Lstat(out); !os.IsNotExist(err) {
		t.Fatalf("deletion not mirrored: %v", err)
	}
	sync(false, path)
}

func TestDevPublicSymlinks(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("symlink creation requires privileges")
	}
	root := t.TempDir()
	cfg := config.Default()
	cfg.Resolve(root)
	UseDevOutDir(root, cfg)
	b := New(root, cfg)
	path := filepath.Join(b.publicDir(), "file")
	out := filepath.Join(cfg.OutDir, "file")
	other := filepath.Join(root, "other")
	for _, dir := range []string{b.publicDir(), cfg.OutDir} {
		if err := os.MkdirAll(dir, 0755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(other, []byte("private"), 0644); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(other, out); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("visible"), 0644); err != nil {
		t.Fatal(err)
	}
	if !b.syncPublic(b.publicDir(), []string{path}, func() {}) {
		t.Fatal("expected symlink to be replaced")
	}
	if got, err := os.ReadFile(other); err != nil || string(got) != "private" {
		t.Fatalf("wrote through a symlink: %q, %v", got, err)
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(other, path); err != nil {
		t.Fatal(err)
	}
	if b.syncPublic(b.publicDir(), []string{path}, func() {}) {
		t.Fatal("published a symlink outside public")
	}
	if got, err := os.ReadFile(out); err != nil || string(got) != "visible" {
		t.Fatalf("changed valid output: %q, %v", got, err)
	}
}
