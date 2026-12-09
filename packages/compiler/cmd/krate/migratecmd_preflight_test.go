package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/migrate"
)

func TestMigrateNextjsPreflightDryRunJSONAndReport(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	write := func(rel, body string) {
		t.Helper()
		p := filepath.Join(root, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(p), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(body), 0644); err != nil {
			t.Fatal(err)
		}
	}
	write("package.json", `{"dependencies":{"next":"15.0.0"}}`)
	write("pages/index.tsx", `export default function Home() { return <main>Home</main>; }`)
	write("pages/posts.tsx", `export async function getStaticProps() { return { props: {} }; }
export default function Posts() { return <main>Posts</main>; }`)
	write("pages/about.tsx", `export default function About() { return <main>About</main>; }`)

	// Dry run human output shows Preflight at the top before Planned files.
	code, out := runKrate(t, "migrate", "nextjs", root)
	if code != 0 {
		t.Fatalf("dry run exit %d:\n%s", code, out)
	}
	pfIdx := strings.Index(out, "Preflight:")
	planIdx := strings.Index(out, "Planned files:")
	if pfIdx < 0 || planIdx < 0 || pfIdx >= planIdx {
		t.Fatalf("expected Preflight block before Planned files:\n%s", out)
	}
	for _, want := range []string{
		"routes: 3 total, 2 auto (67%), 1 manual",
		"blockers:",
		"1. getStaticProps - 1 file, 1 route (pages/posts.tsx)",
		"advisory:",
		"1. install updated dependencies - 1 file (package.json)",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("dry run missing %q:\n%s", want, out)
		}
	}

	// --json includes preflight without breaking existing keys.
	code, jsonOut := runKrate(t, "migrate", "nextjs", root, "--json")
	if code != 0 {
		t.Fatalf("--json exit %d:\n%s", code, jsonOut)
	}
	var raw map[string]json.RawMessage
	if err := json.Unmarshal([]byte(jsonOut), &raw); err != nil {
		t.Fatalf("invalid JSON: %v\n%s", err, jsonOut)
	}
	for _, key := range []string{"root", "framework", "files", "routes", "manual", "preflight"} {
		if _, ok := raw[key]; !ok {
			t.Errorf("--json missing key %q", key)
		}
	}
	var rep migrate.Report
	if err := json.Unmarshal([]byte(jsonOut), &rep); err != nil {
		t.Fatalf("unmarshal Report: %v", err)
	}
	if rep.Preflight == nil {
		t.Fatal("--json preflight is nil")
	}
	if rep.Preflight.Routes.Total != 3 || rep.Preflight.Routes.Auto != 2 || rep.Preflight.Routes.AutoPercent != 67 {
		t.Errorf("--json preflight routes = %+v", rep.Preflight.Routes)
	}
	if rep.Preflight.BlockerCount != 1 || rep.Preflight.AdvisoryCount != 1 {
		t.Errorf("--json preflight manual counts = blocker:%d advisory:%d", rep.Preflight.BlockerCount, rep.Preflight.AdvisoryCount)
	}

	// --report writes the same preflight block into the report file.
	reportPath := filepath.Join(t.TempDir(), "report.json")
	code, repOut := runKrate(t, "migrate", "nextjs", root, "--report", reportPath)
	if code != 0 {
		t.Fatalf("--report exit %d:\n%s", code, repOut)
	}
	data, err := os.ReadFile(reportPath)
	if err != nil {
		t.Fatal(err)
	}
	var fileRep migrate.Report
	if err := json.Unmarshal(data, &fileRep); err != nil {
		t.Fatalf("unmarshal report file: %v", err)
	}
	if fileRep.Preflight == nil || fileRep.Preflight.Routes.AutoPercent != 67 || len(fileRep.Preflight.Blockers) != 1 {
		t.Errorf("--report preflight = %+v", fileRep.Preflight)
	}
}
