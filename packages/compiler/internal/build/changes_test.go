package build

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func changeReportFor(t *testing.T, root, outDir string, st *changeState) *changeReport {
	t.Helper()
	cur, err := hashOutputs(root, outDir)
	if err != nil {
		t.Fatal(err)
	}
	outRel := outRelPath(root, outDir)
	r := diffOutputs(outRel, st.Outputs[outRel], cur)
	st.Outputs[outRel] = cur
	return r
}

func TestChangeReportDiff(t *testing.T) {
	root := t.TempDir()
	out := filepath.Join(root, "dist")
	writeFileRel(t, root, "dist/index.html", "<h1>a</h1>")
	writeFileRel(t, root, "dist/old.css", "body{}")
	writeFileRel(t, root, "dist/.krate/server-bundles/x.server.mjs", "export const a = 1")
	writeFileRel(t, root, "dist/.krate/cache/ignored", "x")
	writeFileRel(t, root, ".krate/actions/a.mjs", "export const a = 1")
	writeFileRel(t, root, ".krate/types/ignored.d.ts", "x")
	writeFileRel(t, root, ".krate/api-server.mjs", "written by serve")

	st := &changeState{Version: 1, Outputs: map[string]map[string]string{}}

	r := changeReportFor(t, root, out, st)
	if !r.Baseline || r.Version != 1 || r.OutDir != "dist" {
		t.Fatalf("baseline header wrong: %+v", r)
	}
	wantAdded := []string{".krate/actions/a.mjs", "dist/.krate/server-bundles/x.server.mjs", "dist/index.html", "dist/old.css"}
	if !reflect.DeepEqual(r.Added, wantAdded) {
		t.Fatalf("added = %v, want %v", r.Added, wantAdded)
	}
	if !r.RestartRequired || !r.StartupChanged {
		t.Fatalf("baseline should require restart: %+v", r)
	}

	r = changeReportFor(t, root, out, st)
	if r.Baseline || r.RestartRequired || r.StartupChanged || r.Unchanged != 4 ||
		len(r.Added)+len(r.Changed)+len(r.Removed)+len(r.StartupFiles) != 0 {
		t.Fatalf("unchanged tree reported changes: %+v", r)
	}

	// A static file change does not touch startup-loaded files.
	writeFileRel(t, root, "dist/index.html", "<h1>b</h1>")
	r = changeReportFor(t, root, out, st)
	if !reflect.DeepEqual(r.Changed, []string{"dist/index.html"}) || r.StartupChanged || len(r.StartupFiles) != 0 || !r.RestartRequired {
		t.Fatalf("static change: %+v", r)
	}

	// Add, remove and a startup-loaded change.
	writeFileRel(t, root, "dist/new/index.html", "<p>n</p>")
	if err := os.Remove(filepath.Join(out, "old.css")); err != nil {
		t.Fatal(err)
	}
	writeFileRel(t, root, "dist/.krate/server-bundles/x.server.mjs", "export const a = 2")
	writeFileRel(t, root, ".krate/actions/a.mjs", "export const a = 2")
	r = changeReportFor(t, root, out, st)
	if !reflect.DeepEqual(r.Added, []string{"dist/new/index.html"}) ||
		!reflect.DeepEqual(r.Removed, []string{"dist/old.css"}) ||
		!reflect.DeepEqual(r.Changed, []string{".krate/actions/a.mjs", "dist/.krate/server-bundles/x.server.mjs"}) {
		t.Fatalf("diff wrong: %+v", r)
	}
	if !r.StartupChanged || !reflect.DeepEqual(r.StartupFiles, []string{".krate/actions/a.mjs", "dist/.krate/server-bundles/x.server.mjs"}) {
		t.Fatalf("startup files wrong: %+v", r)
	}
	if r.Unchanged != 1 {
		t.Fatalf("unchanged = %d, want 1", r.Unchanged)
	}

	// A different outDir keeps its own state.
	writeFileRel(t, root, "alt/index.html", "<h1>a</h1>")
	r = changeReportFor(t, root, filepath.Join(root, "alt"), st)
	if !r.Baseline || r.OutDir != "alt" {
		t.Fatalf("second outDir should start from a baseline: %+v", r)
	}
}

func TestChangeReportIsStartupFile(t *testing.T) {
	cases := map[string]bool{
		"dist/.krate/manifest.json":         true,
		"dist/.krate/api-node/x.mjs":        true,
		"dist/manifest.json":                true,
		".krate/middleware.js":              true,
		"dist/index.html":                   false,
		"dist/assets/app.css":               false,
		"dist/chunks/a.js":                  false,
		"dist/blog/.krate-notes/index.html": false,
		"dist/blog/manifest.json":           false,
		"dist/api-routes.json.txt":          false,
	}
	for rel, want := range cases {
		if got := isStartupFile(rel, "dist"); got != want {
			t.Errorf("isStartupFile(%q) = %v, want %v", rel, got, want)
		}
	}
}

func TestChangeReportEndToEnd(t *testing.T) {
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.tsx", `export default function Home() { return <h1>Home</h1>; }`)
	writeFileRel(t, root, "src/pages/about.tsx", `export default function About() { return <h1>About</h1>; }`)

	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = false

	build := func() *changeReport {
		t.Helper()
		b := New(root, cfg)
		if err := b.BuildAll(); err != nil {
			t.Fatalf("BuildAll: %v", err)
		}
		data, err := os.ReadFile(filepath.Join(cfg.OutDir, ".krate", changesFileName))
		if err != nil {
			t.Fatalf("changes.json missing: %v", err)
		}
		var r changeReport
		if err := json.Unmarshal(data, &r); err != nil {
			t.Fatal(err)
		}
		return &r
	}

	first := build()
	if !first.Baseline || len(first.Added) == 0 || !first.RestartRequired {
		t.Fatalf("first build: %+v", first)
	}

	second := build()
	// Some outputs embed build timestamps; no page or code file may differ.
	for _, p := range append(append([]string{}, second.Added...), append(second.Changed, second.Removed...)...) {
		if p == "dist/sitemap.xml" {
			continue
		}
		t.Errorf("unchanged rebuild reported %s: %+v", p, second)
	}
	if second.Baseline {
		t.Errorf("second build should not be a baseline")
	}

	writeFileRel(t, root, "src/pages/about.tsx", `export default function About() { return <h1>About us</h1>; }`)
	third := build()
	found := false
	for _, p := range third.Changed {
		if p == "dist/about/index.html" || p == "dist/about.html" {
			found = true
		}
		if p == "dist/index.html" {
			t.Errorf("home page reported changed: %+v", third)
		}
	}
	if !found || !third.RestartRequired {
		t.Fatalf("edited page not listed as changed: %+v", third)
	}
}
