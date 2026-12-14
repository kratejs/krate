package build

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func startConfigWatch(t *testing.T, b *Builder, hub *DevHub) {
	t.Helper()
	ready := make(chan struct{})
	b.DevOnWatching = func() { close(ready) }
	ctx, cancel := context.WithCancel(t.Context())
	b.SetContext(ctx)
	done := make(chan error, 1)
	go func() {
		done <- Watch(b, 20*time.Millisecond, hub)
	}()
	t.Cleanup(func() {
		cancel()
		if err := <-done; err != nil && !errors.Is(err, ErrDevRestart) {
			t.Error(err)
		}
	})
	select {
	case <-ready:
	case <-time.After(5 * time.Second):
		t.Fatal("watcher did not start")
	}
}

func startupProject(t *testing.T) (*Builder, *DevHub) {
	t.Helper()
	root := t.TempDir()
	writeProject(t, root, map[string]string{
		"krate.config.ts":     "export default { minify: true }",
		".env":                "TEST=1",
		"src/pages/index.tsx": "import './page.css'; export default function Page(){return <h1>Alpha</h1>}",
		"src/pages/page.css":  "h1 { color: red }",
		"notes/post.md":       "---\ntitle: Before\n---\ncontent\n",
	})
	cfg := config.Default()
	cfg.Content = map[string]any{"blog": map[string]any{"dir": "notes"}}
	cfg.Resolve(root)
	UseDevOutDir(root, cfg)
	b := New(root, cfg)
	b.DevMode = true
	hub := NewDevHub()
	if err := RunInitialDevBuild(b, hub); err != nil {
		t.Fatal(err)
	}
	return b, hub
}

func TestDevWatchDelayedStartupEvents(t *testing.T) {
	b, hub := startupProject(t)
	reloaded := make(chan string, 4)
	b.DevReload = func(reason string) bool { reloaded <- reason; return false }
	events, unsubscribe := hub.Subscribe()
	defer unsubscribe()
	startConfigWatch(t, b, hub)
	// Directory watches can report attribute updates from a project generator
	// after the initial build has already published those exact inputs.
	for _, file := range []string{"krate.config.ts", ".env", "src/pages/index.tsx", "src/pages/page.css", "notes/post.md"} {
		path := filepath.Join(b.Root, file)
		info, err := os.Stat(path)
		if err != nil {
			t.Fatal(err)
		}
		if err := os.Chmod(path, info.Mode()); err != nil {
			t.Fatal(err)
		}
	}
	// Re-save the unchanged config too. It can produce a write even
	// when there is no separate attribute notification.
	if err := os.WriteFile(filepath.Join(b.Root, ".env"), []byte("TEST=1"), 0644); err != nil {
		t.Fatal(err)
	}
	select {
	case ev := <-events:
		t.Fatalf("unexpected activity on unchanged inputs: %v %v", ev.Type, ev.Files)
	case reason := <-reloaded:
		t.Fatalf("unexpected config reload on unchanged %s", reason)
	case <-time.After(150 * time.Millisecond):
	}
	path := filepath.Join(b.Root, ".env")
	overwriteWithSameMetadata(t, path, []byte("TEST=2"))
	select {
	case got := <-reloaded:
		if got != ".env" {
			t.Fatalf("unexpected reload %q", got)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("same-metadata edit never reached reload")
	}
	// A rejected edit must not prevent a restart when the user reverts it.
	overwriteWithSameMetadata(t, path, []byte("TEST=1"))
	select {
	case got := <-reloaded:
		if got != ".env" {
			t.Fatalf("unexpected reload %q", got)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("restoring the original bytes never reached reload")
	}
}

func TestDevWatchConfigBeforeSubscription(t *testing.T) {
	b, hub := startupProject(t)
	reloaded := make(chan string, 1)
	b.DevReload = func(reason string) bool { reloaded <- reason; return true }
	overwriteWithSameMetadata(t, filepath.Join(b.Root, "krate.config.ts"), []byte("export default { minify: null }"))
	if err := os.Remove(filepath.Join(b.Root, ".env")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(b.Root, "tsconfig.json"), []byte("{}"), 0644); err != nil {
		t.Fatal(err)
	}
	startConfigWatch(t, b, hub)
	select {
	case got := <-reloaded:
		for _, name := range []string{".env", "krate.config.ts", "tsconfig.json"} {
			if !strings.Contains(got, name) {
				t.Fatalf("reload %q missing %q", got, name)
			}
		}
	case <-time.After(2 * time.Second):
		t.Fatal("missed config changes before subscription")
	}
	select {
	case <-hub.RestartRequested():
	case <-time.After(time.Second):
		t.Fatal("accepted reload did not request restart")
	}
}

func TestDevWatchWarmStartupEdit(t *testing.T) {
	t.Setenv("KRATE_NO_BUILD_CACHE", "")
	b, hub := startupProject(t)
	// Reuse the page cache. Even on replay the watcher's baseline must
	// describe the bytes the compiler saw, never a post-build reread.
	if err := RunInitialDevBuild(b, hub); err != nil {
		t.Fatal(err)
	}
	if hits, _ := b.diskCache.stats(); hits == 0 {
		t.Fatal("expected a page cache hit")
	}
	page := filepath.Join(b.Root, "src/pages/index.tsx")
	if b.devStartupFiles[page] == "" {
		t.Fatal("no startup digest for replayed page")
	}
	overwriteWithSameMetadata(t, page, []byte("import './page.css'; export default function Page(){return <h1>Bravo</h1>}"))
	startConfigWatch(t, b, hub)
	waitUntilTrue(t, 5*time.Second, "edit saved before the watcher subscribed", func() bool {
		data, err := os.ReadFile(filepath.Join(b.Cfg.OutDir, "index.html"))
		return err == nil && strings.Contains(string(data), "Bravo")
	})
}
