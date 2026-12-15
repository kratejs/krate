package build

import (
	"bytes"
	"context"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/fsnotify/fsnotify"
	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func collectionDevSite(t *testing.T) (*Builder, string, string) {
	t.Helper()
	root := t.TempDir()
	writePage(t, root, "index.tsx", `import {getCollection} from 'krate/content'; export default function Page(){return <main>{getCollection('blog').map(p=><h1>{p.data.title}</h1>)}</main>}`)
	writePage(t, root, "other.tsx", devPage("other"))
	writeContent(t, root, "notes/post.md", "---\ntitle: Before\n---\ncontent\n")
	cfg := config.Default()
	cfg.Content = map[string]any{"blog": map[string]any{"dir": "notes"}}
	cfg.Resolve(root)
	UseDevOutDir(root, cfg)
	b := New(root, cfg)
	b.DevMode = true
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	return b, filepath.Join(root, "notes/post.md"), filepath.Join(cfg.OutDir, "index.html")
}

func replaceEntry(t *testing.T, path string) {
	t.Helper()
	original, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, []byte("---\ntitle: Edited\n---\ncontent\n"), 0644); err != nil {
		t.Fatal(err)
	}
	if err := os.Chtimes(tmp, original.ModTime(), original.ModTime()); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(tmp, path); err != nil {
		t.Fatal(err)
	}
}

func TestDevMixedCollectionAndPageEdit(t *testing.T) {
	for _, mode := range []string{"dev", "build-watch"} {
		t.Run(mode, func(t *testing.T) {
			testMixedCollectionAndPageEdit(t, mode == "dev")
		})
	}
}

func testMixedCollectionAndPageEdit(t *testing.T, dev bool) {
	b, path, out := collectionDevSite(t)
	if !dev {
		b.DevMode = false
		if err := b.BuildAll(); err != nil {
			t.Fatal(err)
		}
	}
	replaceEntry(t, path)
	page := filepath.Join(b.Root, "src/pages/other.tsx")
	writePage(t, b.Root, "other.tsx", devPage("new page"))
	hub := NewDevHub()
	act, restore := b.beginDevActivity(hub, []string{page, path})
	defer restore()
	b.processChanges([]string{page, path}, hub)
	act.End()
	data, err := os.ReadFile(out)
	if err != nil || !strings.Contains(string(data), "Edited") {
		t.Fatalf("collection remained stale after mixed batch: %v", err)
	}
}

func TestDevWatchReconcilesNewEntriesBeforeSubscription(t *testing.T) {
	b, path, out := collectionDevSite(t)
	writeContent(t, b.Root, "notes/.lock.md", "ignored")
	if updates := b.devContent.reconcile(128); len(updates) != 0 {
		t.Fatalf("hidden editor file triggered a rebuild: %v", updates)
	}
	writeContent(t, b.Root, "notes/new.md", "---\ntitle: Created\n---\nbody\n")
	changes := b.devContent.reconcile(128)
	if len(changes) != 1 || changes[0] != filepath.Join(filepath.Dir(path), "new.md") {
		t.Fatalf("missing new article: %v", changes)
	}
	hub := NewDevHub()
	act, restore := b.beginDevActivity(hub, changes)
	defer restore()
	b.processChanges(changes, hub)
	act.End()
	if data, err := os.ReadFile(out); err != nil || !strings.Contains(string(data), "Created") {
		t.Fatalf("new article missing from rendered collection: %v", err)
	}
	if updates := b.devContent.reconcile(128); len(updates) != 0 {
		t.Fatalf("repeated update: %v", updates)
	}
}

func TestDevWatchMissingCollectionRoot(t *testing.T) {
	b, path, _ := collectionDevSite(t)
	dir := filepath.Dir(path)
	if err := os.RemoveAll(dir); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	writeContent(t, b.Root, "notes/section/new.md", "---\ntitle: Created\n---\nbody\n")
	if changes := b.devContent.reconcile(128); len(changes) != 1 || changes[0] != dir {
		t.Fatalf("missing collection root: %v", changes)
	}
}

func TestDevWatchReconcilesReplacementBeforeSubscription(t *testing.T) {
	b, path, out := collectionDevSite(t)
	// Simulate a same-size atomic save after discovery but before Watch.
	replaceEntry(t, path)
	ctx, cancel := context.WithCancel(context.Background())
	b.SetContext(ctx)
	done := make(chan error, 1)
	go func() { done <- Watch(b, 20*time.Millisecond, NewDevHub()) }()
	defer func() {
		cancel()
		if err := <-done; err != nil {
			t.Error(err)
		}
	}()
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		if data, err := os.ReadFile(out); err == nil && strings.Contains(string(data), "Edited") {
			return
		}
		time.Sleep(25 * time.Millisecond)
	}
	t.Fatal("did not serve the saved revision")
}

func overwriteWithSameMetadata(t *testing.T, path string, data []byte) {
	t.Helper()
	before, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, data, 0644); err != nil {
		t.Fatal(err)
	}
	if err := os.Chtimes(path, before.ModTime(), before.ModTime()); err != nil {
		t.Fatal(err)
	}
	after, err := os.Stat(path)
	if err != nil || !os.SameFile(before, after) || before.Size() != after.Size() || !before.ModTime().Equal(after.ModTime()) {
		t.Fatalf("did not preserve file identity, length and time: %v", err)
	}
}

func serveWatchedContent(t *testing.T, b *Builder, hub *DevHub) string {
	t.Helper()
	cfg := b.Cfg
	cfg.Server.Host = "127.0.0.1"
	cfg.DevServer.Port = freePort(t)
	base := fmt.Sprintf("http://127.0.0.1:%d", cfg.DevServer.Port)
	errc := serveInProcess(t, func(ctx context.Context) error {
		return ServeDevContext(ctx, b.Root, cfg, hub, time.Now())
	})
	waitFor(t, "dev document", func() bool {
		select {
		case err := <-errc:
			t.Fatalf("serve failed: %v", err)
		default:
		}
		status, body := httpGet(t, base+"/", "text/html")
		return status == 200 && strings.Contains(body, "Before")
	})
	return base
}

func TestDevWatchSameMetadataBeforeSubscription(t *testing.T) {
	b, path, _ := collectionDevSite(t)
	hub := NewDevHub()
	base := serveWatchedContent(t, b, hub)
	// Write in place before fsnotify can observe anything.
	overwriteWithSameMetadata(t, path, []byte("---\ntitle: Edited\n---\ncontent\n"))
	ctx, cancel := context.WithCancel(t.Context())
	b.SetContext(ctx)
	watcher, err := fsnotify.NewWatcher()
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() {
		done <- watchProject(b, 20*time.Millisecond, hub, func() (*fsnotify.Watcher, error) { return watcher, nil })
	}()
	defer func() {
		cancel()
		if err := <-done; err != nil {
			t.Error(err)
		}
	}()
	waitUntilTrue(t, 5*time.Second, "HTTP response reflecting the in-place edit", func() bool {
		code, body := httpGet(t, base+"/", "text/html")
		return code == 200 && strings.Contains(body, "Edited") && !strings.Contains(body, "Before")
	})
	// A native notification arriving after the recovery build must not
	// publish the same revision twice. A second actual edit with identical
	// metadata must still get through.
	events, unsubscribe := hub.Subscribe()
	defer unsubscribe()
	select {
	case watcher.Events <- fsnotify.Event{Name: path, Op: fsnotify.Write}:
	case <-time.After(5 * time.Second):
		t.Fatal("watcher did not receive late write")
	}
	select {
	case ev := <-events:
		t.Fatalf("a late notification duplicated the recovery build: %s", ev.Type)
	case <-time.After(150 * time.Millisecond):
	}
	overwriteWithSameMetadata(t, path, []byte("---\ntitle: Second\n---\ncontent\n"))
	waitUntilTrue(t, 5*time.Second, "HTTP response reflecting the next actual edit", func() bool {
		code, body := httpGet(t, base+"/", "text/html")
		return code == 200 && strings.Contains(body, "Second") && !strings.Contains(body, "Edited")
	})
}

func TestDevWatchErrorReconcilesMissedPages(t *testing.T) {
	b, _, _ := collectionDevSite(t)
	hub := NewDevHub()
	base := serveWatchedContent(t, b, hub)
	ready := make(chan struct{})
	b.DevOnWatching = func() { close(ready) }
	ctx, cancel := context.WithCancel(t.Context())
	b.SetContext(ctx)
	done := make(chan error, 1)
	watcher, err := fsnotify.NewWatcher()
	if err != nil {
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
	// Remove a real watch before both edits. Neither page is a collection
	// entry, so periodic content reconciliation cannot rescue this test.
	if err := watcher.Remove(b.Cfg.PagesDir); err != nil {
		t.Fatal(err)
	}
	writePage(t, b.Root, "other.tsx", devPage("missed-edit"))
	writePage(t, b.Root, "nested/index.tsx", devPage("missed-directory"))
	select {
	case watcher.Errors <- fsnotify.ErrEventOverflow:
	case <-time.After(5 * time.Second):
		t.Fatal("watcher did not receive overflow")
	}
	expect := func(path, marker string) {
		t.Helper()
		waitUntilTrue(t, 5*time.Second, marker, func() bool {
			code, body := httpGet(t, base+path, "text/html")
			return code == 200 && strings.Contains(body, marker)
		})
	}
	expect("/other/", "missed-edit")
	expect("/nested/", "missed-directory")
	writePage(t, b.Root, "nested/index.tsx", devPage("next-live-edit"))
	expect("/nested/", "next-live-edit")
}

func TestDevContentRecoveryRotation(t *testing.T) {
	dir := t.TempDir()
	d := &devContentInputs{roots: []string{dir}}
	var last string
	for i := range 257 {
		last = filepath.Join(dir, fmt.Sprintf("post-%03d.md", i))
		data := []byte("before")
		if err := os.WriteFile(last, data, 0644); err != nil {
			t.Fatal(err)
		}
		d.record(last).parsed(data)
	}
	overwriteWithSameMetadata(t, last, []byte("edited"))
	start := time.Now()
	for tick := 1; tick <= 3; tick++ {
		changes := d.reconcile(128)
		if tick < 3 && len(changes) != 0 || tick == 3 && !slices.Equal(changes, []string{last}) {
			t.Fatalf("unexpected rotation at tick %d: %v", tick, changes)
		}
	}
	t.Logf("257 files checked in 3 one-second ticks, %s of scan work", time.Since(start))
	for range 3 {
		if changes := d.reconcile(128); len(changes) != 0 {
			t.Fatalf("repeated changes without a new edit: %v", changes)
		}
	}
}

func TestDevContentRecoveryByteBudget(t *testing.T) {
	d := &devContentInputs{}
	path := filepath.Join(t.TempDir(), "large.md")
	data := bytes.Repeat([]byte("a"), devContentReadBudget+1)
	if err := os.WriteFile(path, data, 0644); err != nil {
		t.Fatal(err)
	}
	d.record(path).parsed(data)
	data[len(data)-1] = 'b'
	overwriteWithSameMetadata(t, path, data)
	if changes := d.reconcile(128); len(changes) != 0 || d.offset != devContentReadBudget {
		t.Fatalf("exceeded byte budget: %d, %v", d.offset, changes)
	}
	if changes := d.reconcile(128); !slices.Equal(changes, []string{path}) || d.offset != 0 {
		t.Fatalf("missed tail edit: %v", changes)
	}
}

func TestDevContentRecoveryRenameAndDelete(t *testing.T) {
	b, path, output := collectionDevSite(t)
	newName := filepath.Join(filepath.Dir(path), "renamed.md")
	if err := os.Rename(path, newName); err != nil {
		t.Fatal(err)
	}
	changes := b.devContent.reconcile(128)
	if !slices.Contains(changes, path) || !slices.Contains(changes, newName) {
		t.Fatalf("missed rename: %v", changes)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(newName); err != nil {
		t.Fatal(err)
	}
	changes = b.devContent.reconcile(128)
	if !slices.Contains(changes, newName) {
		t.Fatalf("missed deletion: %v", changes)
	}
	b.processChanges(changes, nil)
	if data, err := os.ReadFile(output); err != nil || strings.Contains(string(data), "Before") {
		t.Fatalf("deleted article remained in the document: %v", err)
	}
}

// Measure a complete rotation without waiting for real one-second ticks.
func BenchmarkDevContentRecoveryScan(b *testing.B) {
	dir := b.TempDir()
	d := &devContentInputs{}
	data := bytes.Repeat([]byte("body"), 1024)
	const count = 3001
	for i := range count {
		path := filepath.Join(dir, fmt.Sprintf("post-%04d.md", i))
		if err := os.WriteFile(path, data, 0644); err != nil {
			b.Fatal(err)
		}
		d.record(path).parsed(data)
	}
	b.SetBytes(count * int64(len(data)))
	b.ReportAllocs()
	for b.Loop() {
		for left := count; left > 0; left -= 128 {
			if changes := d.reconcile(min(128, left)); len(changes) != 0 {
				b.Fatal("unexpected changes", changes)
			}
		}
	}
	b.ReportMetric((count+127)/128, "ticks/rotation")
}

func TestDevContentRemembersAllParsedFiles(t *testing.T) {
	root := t.TempDir()
	b := New(root, contentConfigFor(root, map[string]any{"title": "string"}))
	b.DevMode = true
	const body = "---\ntitle: Test\n---\nstart"
	var paths []string
	for i := range 65 {
		name := fmt.Sprintf("content/blog/note-%02d.md", i)
		writeFileRel(t, root, name, body)
		paths = append(paths, filepath.Join(root, name))
	}
	if r := b.prepareContent(); len(r.Validation) > 0 {
		t.Fatal(r.Validation)
	}
	d := b.devContent
	d.published = true
	for _, path := range paths {
		if !d.alreadyPublished(path) {
			t.Fatalf("lost published digest for %s", path)
		}
	}
	overwriteWithSameMetadata(t, paths[0], []byte(strings.Replace(body, "start", "later", 1)))
	if changes := d.reconcile(128); len(changes) != 1 || changes[0] != paths[0] {
		t.Fatalf("missed same-metadata edit: %v", changes)
	}
}
