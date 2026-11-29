package mcp

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestGitDiffShowsWorkingTreeChangesButNotProtectedFiles(t *testing.T) {
	if _, err := exec.LookPath("git"); err != nil {
		t.Skip("git not installed")
	}
	svc := newTestService(t, map[string]string{
		"src/pages/index.tsx": "export default function Home() { return <h1>Home</h1>; }\n",
		".env":                "TOKEN=one\n",
	})
	git := func(args ...string) {
		t.Helper()
		cmd := exec.Command("git", append([]string{"-C", svc.root, "-c", "user.name=t", "-c", "user.email=t@example.invalid"}, args...)...)
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v\n%s", args, err, out)
		}
	}
	git("init", "-q")
	git("add", "-A")
	git("commit", "-qm", "init")
	writeFile(t, svc.root, "src/pages/index.tsx", "export default function Home() { return <h1>Welcome</h1>; }\n")
	writeFile(t, svc.root, ".env", "TOKEN=two-secret\n")
	writeFile(t, svc.root, "src/pages/new.tsx", "export default function New() { return <p>new</p>; }\n")

	out, res := invoke(t, svc, "git_diff", nil)
	if res.IsError {
		t.Fatalf("git_diff: %v", res.Content)
	}
	diff, _ := out["diff"].(string)
	if !strings.Contains(diff, "+export default function Home() { return <h1>Welcome</h1>; }") {
		t.Fatalf("diff lacks the page edit:\n%s", diff)
	}
	if strings.Contains(res.Content[0].Text, "two-secret") {
		t.Fatal("git_diff leaked a protected file's content")
	}
	paths := map[string]string{}
	for _, c := range list(t, out, "changes") {
		paths[asMap(c)["path"].(string)] = asMap(c)["status"].(string)
	}
	if paths["src/pages/new.tsx"] != "untracked" || paths["src/pages/index.tsx"] != "modified" {
		t.Fatalf("changes = %v", paths)
	}
	if _, ok := paths[".env"]; ok {
		t.Fatal(".env should be withheld, not listed")
	}
}

func TestReadsInsideALinkedPackage(t *testing.T) {
	outside := t.TempDir()
	writeFile(t, outside, "pkg/package.json", `{"name":"@acme/ui"}`)
	writeFile(t, outside, "pkg/index.d.ts", "export declare function Button(): any;\n")
	writeFile(t, outside, "secret.txt", "nope\n")
	svc := newTestService(t, map[string]string{"src/pages/index.tsx": "export default function Home() { return <h1>Home</h1>; }\n"})
	if err := os.MkdirAll(filepath.Join(svc.root, "node_modules/@acme"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(outside, "pkg"), filepath.Join(svc.root, "node_modules/@acme/ui")); err != nil {
		t.Skip("symlinks unavailable: ", err)
	}
	if err := os.Symlink(outside, filepath.Join(svc.root, "node_modules/evil")); err != nil {
		t.Fatal(err)
	}

	out, res := invoke(t, svc, "read_file", map[string]any{"path": "node_modules/@acme/ui/index.d.ts"})
	if res.IsError || !strings.Contains(out["content"].(string), "Button") {
		t.Fatalf("reading a linked package: %v", res.Content)
	}
	listed, res := invoke(t, svc, "list_files", map[string]any{"dir": "node_modules/@acme/ui"})
	if res.IsError || !strings.Contains(strings.Join(strs(list(t, listed, "files")), ","), "node_modules/@acme/ui/index.d.ts") {
		t.Fatalf("listing a linked package: %v", res.Content)
	}
	// A link to a directory that is not a package, and writes, stay refused.
	if _, res = invoke(t, svc, "read_file", map[string]any{"path": "node_modules/evil/secret.txt"}); !res.IsError {
		t.Fatal("read through a non-package link should be refused")
	}
	if _, res = invoke(t, svc, "edit_file", map[string]any{"path": "node_modules/@acme/ui/index.d.ts", "content": "x", "apply": true}); !res.IsError {
		t.Fatal("writes into a linked package should be refused")
	}
}

func TestEditFileAcceptsPath(t *testing.T) {
	svc := newTestService(t, map[string]string{"src/styles/main.css": "a { color: red; }\n"})
	_, res := invoke(t, svc, "edit_file", map[string]any{"path": "src/styles/main.css", "find": "red", "replace": "blue", "apply": true})
	if res.IsError {
		t.Fatalf("edit_file with path: %v", res.Content)
	}
	got, _ := os.ReadFile(filepath.Join(svc.root, "src/styles/main.css"))
	if !strings.Contains(string(got), "blue") {
		t.Fatalf("file = %s", got)
	}
}

func TestGetDiagnosticsLabelsTheSource(t *testing.T) {
	svc := newTestService(t, map[string]string{
		"src/pages/index.tsx": "export default function Home() { return <main><h1>Home</h1><img src=\"/a.png\" /></main>; }\n",
	})
	out, res := invoke(t, svc, "get_diagnostics", nil)
	if res.IsError {
		t.Fatalf("get_diagnostics: %v", res.Content)
	}
	if out["ok"] != true || !strings.Contains(out["summary"].(string), "The build passes") {
		t.Fatalf("summary = %v", out["summary"])
	}
	for _, d := range list(t, out, "diagnostics") {
		if src := asMap(d)["source"]; src != "check" {
			t.Fatalf("a passing build reported a %v diagnostic: %v", src, d)
		}
	}

	broken := newTestService(t, map[string]string{"src/pages/index.tsx": "export default function Home() { return <h1>Home<h1>; }\n"})
	out, _ = invoke(t, broken, "get_diagnostics", nil)
	ds := list(t, out, "diagnostics")
	if out["ok"] != false || len(ds) == 0 || asMap(ds[0])["source"] != "build" {
		t.Fatalf("broken build diagnostics = %v", out)
	}
}
