package build

import (
	"bufio"
	"context"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

func TestDevReloadResumesAcrossMissedBuilds(t *testing.T) {
	root := t.TempDir()
	cfg := config.Default()
	UseDevOutDir(root, cfg)
	cfg.Server.Host = "127.0.0.1"
	cfg.DevServer.Port = freePort(t)
	writeProjectFile(t, root, ".krate/dev-out/index.html", "<h1>test</h1>")
	hub := NewDevHub()
	errc := serveInProcess(t, func(ctx context.Context) error {
		return ServeDevContext(ctx, root, cfg, hub, time.Now())
	})
	base := fmt.Sprintf("http://127.0.0.1:%d", cfg.DevServer.Port)
	waitFor(t, "dev server", func() bool {
		select {
		case err := <-errc:
			t.Fatalf("dev server exited: %v", err)
		default:
		}
		status, _ := httpGet(t, base+"/healthz", "")
		return status == http.StatusOK
	})
	open := func(since, last string) func(string) string {
		t.Helper()
		req, err := http.NewRequestWithContext(t.Context(), "GET", base+"/__krate/hotreload?since="+since, nil)
		if err != nil {
			t.Fatal(err)
		}
		if last != "" {
			req.Header.Set("Last-Event-ID", last)
		}
		resp, err := (&http.Client{Timeout: 10 * time.Second}).Do(req)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = resp.Body.Close() })
		sc := bufio.NewScanner(resp.Body)
		return func(event string) string {
			t.Helper()
			var frame strings.Builder
			for sc.Scan() && sc.Text() != "" {
				frame.WriteString(sc.Text() + "\n")
			}
			if !strings.Contains(frame.String(), "event: "+event+"\n") {
				t.Fatalf("expected %s, got %q (%v)", event, frame.String(), sc.Err())
			}
			return frame.String()
		}
	}
	before := hub.documentRevision()
	hub.Publish(DevEvent{Type: "reload", Routes: []string{"/"}})
	hub.Publish(DevEvent{Type: "reload", Routes: []string{"/elsewhere"}, CSSOnly: true})
	current := hub.documentRevision()
	if current == before || current == NewDevHub().documentRevision() {
		t.Fatal("a rebuild or restart reused an older document identity")
	}
	late := open(before, "")
	late("connected")
	if frame := late("reload"); !strings.Contains(frame, "id: "+current+"\n") || !strings.Contains(frame, "data: {}\n") {
		t.Fatal("catch-up used the most recent partial update", frame)
	}
	// The reconnect header wins over the old navigation token, so an
	// up-to-date tab receives only the next ordinary partial update.
	resumed := open(before, current)
	resumed("connected")
	hub.Publish(DevEvent{Type: "reload", Routes: []string{"/next"}, CSSOnly: true})
	if frame := resumed("reload"); !strings.Contains(frame, `"pages":["/next"],"cssOnly":true`) {
		t.Fatal("unexpected full refresh", frame)
	}
	rejoined := open(hub.documentRevision(), current)
	rejoined("connected")
	if frame := rejoined("reload"); !strings.Contains(frame, "data: {}\n") {
		t.Fatal("missed a disconnected tab's update", frame)
	}
	hub.Publish(DevEvent{Type: "reload", Diagnostics: []diag.Diagnostic{{Message: "broken"}}})
	failed := open(before, "")
	failed("connected")
	if frame := failed("build-error"); !strings.Contains(frame, "broken") {
		t.Fatal("lost the build error", frame)
	}
	hub.Publish(DevEvent{Type: "reload", Routes: []string{"/other"}, CSSOnly: true})
	if frame := failed("reload"); strings.Contains(frame, "pages") || strings.Contains(frame, `"cssOnly":true`) {
		t.Fatal("the error shell would not recover", frame)
	}
}

func TestDevReloadSlowSubscriberKeepsFinalResult(t *testing.T) {
	hub := NewDevHub()
	slow, cancel := hub.Subscribe()
	defer cancel()
	fast, stop := hub.Subscribe()
	defer stop()
	for range cap(slow) {
		hub.Publish(DevEvent{Type: "reload", Routes: []string{"/first"}})
		<-fast
	}
	hub.Publish(DevEvent{Type: "reload", Routes: []string{"/last"}, CSSOnly: true})
	if ev := <-slow; len(slow) != 0 || ev.revision != hub.documentRevision() || len(ev.Routes) != 0 || ev.CSSOnly || !ev.BuildOK {
		t.Fatalf("slow reader got stale state: %+v", ev)
	}
	if ev := <-fast; !ev.CSSOnly || strings.Join(ev.Routes, ",") != "/last" {
		t.Fatalf("one slow reader disrupted another: %+v", ev)
	}
	for range cap(slow) {
		hub.Publish(DevEvent{Type: "build-start"})
	}
	hub.Publish(DevEvent{Type: "reload", Diagnostics: []diag.Diagnostic{{Message: "broken"}}})
	if ev := <-slow; len(slow) != 0 || len(ev.Diagnostics) != 1 || ev.BuildOK {
		t.Fatalf("dropped final failed build: %+v", ev)
	}
}

func TestWatchFlushesDuringContinuousWrites(t *testing.T) {
	root := t.TempDir()
	const page = "src/pages/index.tsx"
	writeProjectFile(t, root, page, devPage("first"))
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	UseDevOutDir(root, cfg)
	b := New(root, cfg)
	b.DevMode = true
	started := make(chan struct{})
	b.DevOnWatching = func() { close(started) }
	ctx, cancel := context.WithCancel(t.Context())
	b.SetContext(ctx)
	hub := NewDevHub()
	events, unsubscribe := hub.Subscribe()
	defer unsubscribe()
	done := make(chan error, 1)
	go func() { done <- Watch(b, 200*time.Millisecond, hub) }()
	defer func() { cancel(); <-done }()
	select {
	case <-started:
	case <-time.After(10 * time.Second):
		t.Fatal("watcher did not start")
	}
	tick := time.NewTicker(25 * time.Millisecond)
	defer tick.Stop()
	timeout := time.After(4 * time.Second)
	writes := 0
	for {
		select {
		case <-tick.C:
			writes++
			if err := os.WriteFile(filepath.Join(root, page), []byte(devPage(fmt.Sprintf("during-%d", writes))), 0644); err != nil {
				t.Fatal(err)
			}
		case ev := <-events:
			if ev.Type == "reload" && ev.BuildOK {
				out, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
				if err != nil || !strings.Contains(string(out), "during-") {
					t.Fatalf("continuous updates produced no new page: %v", err)
				}
				return
			}
		case <-timeout:
			t.Fatalf("%d writes postponed a rebuild indefinitely", writes)
		}
	}
}
