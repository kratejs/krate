package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/diag"
)

func readJSONMap(t *testing.T, path string) map[string]any {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read %s: %v", path, err)
	}
	var out map[string]any
	if err := json.Unmarshal(data, &out); err != nil {
		t.Fatalf("unmarshal %s: %v\ncontent:\n%s", path, err, string(data))
	}
	return out
}

func TestMCPInstallFreshWrite(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()

	results, errs := installMCPConfigs(dir, mcpInstallOptions{})
	if len(errs) > 0 {
		t.Fatalf("unexpected errors: %v", errs)
	}
	if len(results) != 3 {
		t.Fatalf("got %d results, want 3", len(results))
	}
	for _, r := range results {
		if r.Status != mcpInstallCreated {
			t.Errorf("%s: got status %q, want %q", r.RelPath, r.Status, mcpInstallCreated)
		}
	}

	wantClaudeCursor := map[string]any{
		"mcpServers": map[string]any{
			"krate": map[string]any{
				"command": "krate",
				"args":    []any{"mcp"},
			},
		},
	}
	wantVSCode := map[string]any{
		"servers": map[string]any{
			"krate": map[string]any{
				"type":    "stdio",
				"command": "krate",
				"args":    []any{"mcp"},
			},
		},
	}

	if got := readJSONMap(t, filepath.Join(dir, ".mcp.json")); !reflect.DeepEqual(got, wantClaudeCursor) {
		t.Errorf(".mcp.json mismatch:\ngot:  %#v\nwant: %#v", got, wantClaudeCursor)
	}
	if got := readJSONMap(t, filepath.Join(dir, ".cursor", "mcp.json")); !reflect.DeepEqual(got, wantClaudeCursor) {
		t.Errorf(".cursor/mcp.json mismatch:\ngot:  %#v\nwant: %#v", got, wantClaudeCursor)
	}
	if got := readJSONMap(t, filepath.Join(dir, ".vscode", "mcp.json")); !reflect.DeepEqual(got, wantVSCode) {
		t.Errorf(".vscode/mcp.json mismatch:\ngot:  %#v\nwant: %#v", got, wantVSCode)
	}

	// Re-running is idempotent and reports unchanged.
	results2, errs2 := installMCPConfigs(dir, mcpInstallOptions{})
	if len(errs2) > 0 {
		t.Fatalf("second run errors: %v", errs2)
	}
	for _, r := range results2 {
		if r.Status != mcpInstallUnchanged {
			t.Errorf("second run %s: got status %q, want %q", r.RelPath, r.Status, mcpInstallUnchanged)
		}
	}
}

func TestMCPInstallMergePreservesOtherServersAndUnknownKeys(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()

	claudeInitial := `{
  "$schema": "https://example.com/mcp.schema.json",
  "customTop": { "keep": true },
  "mcpServers": {
    "github": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": { "GITHUB_TOKEN": "placeholder" }
    }
  }
}
`
	if err := os.WriteFile(filepath.Join(dir, ".mcp.json"), []byte(claudeInitial), 0o644); err != nil {
		t.Fatal(err)
	}

	vscodeDir := filepath.Join(dir, ".vscode")
	if err := os.MkdirAll(vscodeDir, 0o755); err != nil {
		t.Fatal(err)
	}
	vscodeInitial := `{
  "inputs": [
    { "id": "api-key", "type": "promptString", "description": "API Key" }
  ],
  "servers": {
    "other": {
      "type": "stdio",
      "command": "node",
      "args": ["server.js"]
    }
  }
}
`
	if err := os.WriteFile(filepath.Join(vscodeDir, "mcp.json"), []byte(vscodeInitial), 0o644); err != nil {
		t.Fatal(err)
	}

	results, errs := installMCPConfigs(dir, mcpInstallOptions{})
	if len(errs) > 0 {
		t.Fatalf("unexpected errors: %v", errs)
	}

	statusByClient := map[string]mcpInstallStatus{}
	for _, r := range results {
		statusByClient[r.Client] = r.Status
	}
	if statusByClient["claude"] != mcpInstallUpdated {
		t.Errorf("claude status = %q, want %q", statusByClient["claude"], mcpInstallUpdated)
	}
	if statusByClient["cursor"] != mcpInstallCreated {
		t.Errorf("cursor status = %q, want %q", statusByClient["cursor"], mcpInstallCreated)
	}
	if statusByClient["vscode"] != mcpInstallUpdated {
		t.Errorf("vscode status = %q, want %q", statusByClient["vscode"], mcpInstallUpdated)
	}

	gotClaude := readJSONMap(t, filepath.Join(dir, ".mcp.json"))
	if gotClaude["$schema"] != "https://example.com/mcp.schema.json" {
		t.Errorf("lost $schema: %#v", gotClaude["$schema"])
	}
	if !reflect.DeepEqual(gotClaude["customTop"], map[string]any{"keep": true}) {
		t.Errorf("lost customTop: %#v", gotClaude["customTop"])
	}
	servers := gotClaude["mcpServers"].(map[string]any)
	if _, ok := servers["github"]; !ok {
		t.Errorf("lost existing github server: %#v", servers)
	}
	wantKrate := map[string]any{"command": "krate", "args": []any{"mcp"}}
	if !reflect.DeepEqual(servers["krate"], wantKrate) {
		t.Errorf("claude krate entry = %#v, want %#v", servers["krate"], wantKrate)
	}

	gotVSCode := readJSONMap(t, filepath.Join(vscodeDir, "mcp.json"))
	if _, ok := gotVSCode["inputs"]; !ok {
		t.Errorf("lost inputs in .vscode/mcp.json: %#v", gotVSCode)
	}
	vServers := gotVSCode["servers"].(map[string]any)
	if _, ok := vServers["other"]; !ok {
		t.Errorf("lost existing other server in .vscode/mcp.json: %#v", vServers)
	}
	wantVKrate := map[string]any{"type": "stdio", "command": "krate", "args": []any{"mcp"}}
	if !reflect.DeepEqual(vServers["krate"], wantVKrate) {
		t.Errorf("vscode krate entry = %#v, want %#v", vServers["krate"], wantVKrate)
	}
}

func TestMCPInstallExistingDifferingEntrySkipVsForce(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()

	initial := `{
  "mcpServers": {
    "krate": {
      "command": "krate",
      "args": ["mcp", "--tools", "all"]
    },
    "other": {
      "command": "other-mcp",
      "args": []
    }
  }
}
`
	mcpPath := filepath.Join(dir, ".mcp.json")
	if err := os.WriteFile(mcpPath, []byte(initial), 0o644); err != nil {
		t.Fatal(err)
	}

	// Without --force: leave untouched and report conflict.
	results, errs := installMCPConfigs(dir, mcpInstallOptions{Client: "claude"})
	if len(errs) > 0 {
		t.Fatalf("unexpected errors: %v", errs)
	}
	if len(results) != 1 || results[0].Status != mcpInstallConflict {
		t.Fatalf("got results %+v, want single conflict", results)
	}
	var out bytes.Buffer
	printMCPInstallResults(&out, results, false)
	if !strings.Contains(out.String(), "skipped") || !strings.Contains(out.String(), "--force") {
		t.Errorf("expected skip notice mentioning --force, got:\n%s", out.String())
	}
	afterSkip, err := os.ReadFile(mcpPath)
	if err != nil {
		t.Fatal(err)
	}
	if string(afterSkip) != initial {
		t.Errorf("file was modified despite differing entry without --force:\n%s", string(afterSkip))
	}

	// With --force: replace krate entry while keeping other servers.
	resultsForce, errsForce := installMCPConfigs(dir, mcpInstallOptions{Client: "claude", Force: true})
	if len(errsForce) > 0 {
		t.Fatalf("unexpected errors with --force: %v", errsForce)
	}
	if len(resultsForce) != 1 || resultsForce[0].Status != mcpInstallOverwritten {
		t.Fatalf("got results %+v, want single overwritten", resultsForce)
	}
	got := readJSONMap(t, mcpPath)
	servers := got["mcpServers"].(map[string]any)
	wantKrate := map[string]any{"command": "krate", "args": []any{"mcp"}}
	if !reflect.DeepEqual(servers["krate"], wantKrate) {
		t.Errorf("krate after --force = %#v, want %#v", servers["krate"], wantKrate)
	}
	if _, ok := servers["other"]; !ok {
		t.Errorf("other server lost after --force: %#v", servers)
	}
}

func TestMCPInstallInvalidJSONDoesNotClobber(t *testing.T) {
	t.Parallel()

	cases := []struct {
		name    string
		content string
		wantMsg string
	}{
		{
			name:    "syntax error",
			content: "{\n  \"mcpServers\": {\n    \"krate\": \n}\n",
			wantMsg: "invalid JSON",
		},
		{
			name:    "top level array",
			content: "[]\n",
			wantMsg: "invalid JSON",
		},
		{
			name:    "top level null",
			content: "null\n",
			wantMsg: "expected a JSON object",
		},
		{
			name:    "non-object mcpServers",
			content: `{"mcpServers": ["not-an-object"]}` + "\n",
			wantMsg: "must be a JSON object",
		},
	}

	for _, tc := range cases {
		tc := tc
		t.Run(tc.name, func(t *testing.T) {
			t.Parallel()
			dir := t.TempDir()
			mcpPath := filepath.Join(dir, ".mcp.json")
			if err := os.WriteFile(mcpPath, []byte(tc.content), 0o644); err != nil {
				t.Fatal(err)
			}

			_, errs := installMCPConfigs(dir, mcpInstallOptions{Client: "claude"})
			if len(errs) == 0 {
				t.Fatalf("expected error for %s, got none", tc.name)
			}
			var d diag.Diagnostic
			if !errors.As(errs[0], &d) {
				t.Fatalf("expected diag.Diagnostic, got %T: %v", errs[0], errs[0])
			}
			if d.File != ".mcp.json" {
				t.Errorf("diag.File = %q, want .mcp.json", d.File)
			}
			if d.Hint == "" {
				t.Errorf("expected actionable Hint on diagnostic: %+v", d)
			}
			if !strings.Contains(d.Message, tc.wantMsg) {
				t.Errorf("diag.Message = %q, want substring %q", d.Message, tc.wantMsg)
			}

			// File must remain untouched.
			after, err := os.ReadFile(mcpPath)
			if err != nil {
				t.Fatal(err)
			}
			if string(after) != tc.content {
				t.Errorf("invalid JSON file was clobbered:\ngot:  %q\nwant: %q", string(after), tc.content)
			}
		})
	}
}

func TestMCPInstallDryRunWritesNothing(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()

	results, errs := installMCPConfigs(dir, mcpInstallOptions{DryRun: true})
	if len(errs) > 0 {
		t.Fatalf("unexpected errors: %v", errs)
	}
	if len(results) != 3 {
		t.Fatalf("got %d results, want 3", len(results))
	}

	for _, rel := range []string{".mcp.json", ".cursor/mcp.json", ".vscode/mcp.json"} {
		if _, err := os.Stat(filepath.Join(dir, rel)); !os.IsNotExist(err) {
			t.Errorf("--dry-run created %s", rel)
		}
	}

	var out bytes.Buffer
	printMCPInstallResults(&out, results, true)
	got := out.String()
	if !strings.Contains(got, "dry run") || !strings.Contains(got, "would create") {
		t.Errorf("unexpected dry-run output:\n%s", got)
	}
}

func TestMCPInstallClientSelection(t *testing.T) {
	t.Parallel()

	cases := []struct {
		client   string
		wantFile string
		notExist []string
	}{
		{
			client:   "claude",
			wantFile: ".mcp.json",
			notExist: []string{".cursor/mcp.json", ".vscode/mcp.json"},
		},
		{
			client:   "cursor",
			wantFile: ".cursor/mcp.json",
			notExist: []string{".mcp.json", ".vscode/mcp.json"},
		},
		{
			client:   "vscode",
			wantFile: ".vscode/mcp.json",
			notExist: []string{".mcp.json", ".cursor/mcp.json"},
		},
	}

	for _, tc := range cases {
		tc := tc
		t.Run(tc.client, func(t *testing.T) {
			t.Parallel()
			dir := t.TempDir()
			results, errs := installMCPConfigs(dir, mcpInstallOptions{Client: tc.client})
			if len(errs) > 0 {
				t.Fatalf("unexpected errors: %v", errs)
			}
			if len(results) != 1 || results[0].Client != tc.client {
				t.Fatalf("got results %+v, want single %s", results, tc.client)
			}
			if _, err := os.Stat(filepath.Join(dir, tc.wantFile)); err != nil {
				t.Errorf("expected %s to exist: %v", tc.wantFile, err)
			}
			for _, absent := range tc.notExist {
				if _, err := os.Stat(filepath.Join(dir, absent)); !os.IsNotExist(err) {
					t.Errorf("expected %s not to exist when --client %s", absent, tc.client)
				}
			}
		})
	}

	// Unknown client returns diagnostic with hint.
	_, errs := installMCPConfigs(t.TempDir(), mcpInstallOptions{Client: "unknown"})
	if len(errs) == 0 {
		t.Fatal("expected error for unknown client")
	}
	var d diag.Diagnostic
	if !errors.As(errs[0], &d) || d.Hint == "" {
		t.Errorf("expected diag.Diagnostic with Hint, got %T: %v", errs[0], errs[0])
	}
}

func TestMCPInstallRejectsSymlinkEscape(t *testing.T) {
	t.Parallel()
	if runtime.GOOS == "windows" {
		t.Skip("symlink creation requires elevated privileges on Windows")
	}
	dir := t.TempDir()
	outside := t.TempDir()
	if err := os.Symlink(outside, filepath.Join(dir, ".cursor")); err != nil {
		t.Fatal(err)
	}

	_, errs := installMCPConfigs(dir, mcpInstallOptions{Client: "cursor"})
	if len(errs) == 0 {
		t.Fatal("expected error for symlink escaping project root")
	}
	if _, err := os.Stat(filepath.Join(outside, "mcp.json")); !os.IsNotExist(err) {
		t.Fatal("wrote outside project root through symlink")
	}
}

func TestMCPInstallCLI(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()

	code, out := runKrate(t, "mcp", "install", dir, "--client", "claude", "--dry-run")
	if code != 0 {
		t.Fatalf("dry-run exit %d:\n%s", code, out)
	}
	if !strings.Contains(out, ".mcp.json") || !strings.Contains(out, "would create") {
		t.Errorf("unexpected dry-run output:\n%s", out)
	}
	if _, err := os.Stat(filepath.Join(dir, ".mcp.json")); !os.IsNotExist(err) {
		t.Fatalf("dry-run created .mcp.json")
	}

	code, out = runKrate(t, "mcp", "install", dir, "--client", "claude")
	if code != 0 {
		t.Fatalf("install exit %d:\n%s", code, out)
	}
	if !strings.Contains(out, ".mcp.json") || !strings.Contains(out, "created") {
		t.Errorf("unexpected install output:\n%s", out)
	}

	// Invalid --client flag fails cleanly.
	code, out = runKrate(t, "mcp", "install", dir, "--client", "nope")
	if code == 0 || !strings.Contains(out, "--client must be") {
		t.Errorf("invalid --client: exit %d, out:\n%s", code, out)
	}

	// Invalid JSON exits 1 with hint.
	badDir := t.TempDir()
	if err := os.WriteFile(filepath.Join(badDir, ".mcp.json"), []byte("{bad"), 0o644); err != nil {
		t.Fatal(err)
	}
	code, out = runKrate(t, "mcp", "install", badDir, "--client", "claude")
	if code == 0 || !strings.Contains(out, "hint:") {
		t.Errorf("invalid JSON: exit %d, out:\n%s", code, out)
	}
}

func TestMCPLauncher(t *testing.T) {
	t.Parallel()
	onPath := func(string) (string, error) { return "/usr/local/bin/krate", nil }
	offPath := func(string) (string, error) { return "", errors.New("not found") }

	bare := t.TempDir()
	local := t.TempDir()
	pkg := filepath.Join(local, "node_modules", "@krate", "core")
	if err := os.MkdirAll(pkg, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(pkg, "package.json"), []byte("{}"), 0o644); err != nil {
		t.Fatal(err)
	}

	cases := []struct {
		name     string
		root     string
		goos     string
		lookPath func(string) (string, error)
		command  string
		args     []string
	}{
		{"global krate", bare, "linux", onPath, "krate", []string{"mcp"}},
		{"local install wins over PATH", local, "linux", onPath, "npx", []string{"--no", "krate", "mcp"}},
		{"nothing installed", bare, "darwin", offPath, "npx", []string{"--no", "krate", "mcp"}},
		{"local install on windows", local, "windows", offPath, "cmd", []string{"/c", "npx", "--no", "krate", "mcp"}},
	}
	for _, tc := range cases {
		command, args := mcpLauncher(tc.root, tc.goos, tc.lookPath)
		if command != tc.command || !reflect.DeepEqual(args, tc.args) {
			t.Errorf("%s: got %s %v, want %s %v", tc.name, command, args, tc.command, tc.args)
		}
	}
}

func TestMCPInstallUsesLauncherOverride(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	opts := mcpInstallOptions{Client: "vscode", Command: "npx", Args: []string{"--no", "krate", "mcp"}}
	if _, errs := installMCPConfigs(dir, opts); len(errs) > 0 {
		t.Fatalf("install: %v", errs)
	}
	got := readJSONMap(t, filepath.Join(dir, ".vscode", "mcp.json"))
	want := map[string]any{"servers": map[string]any{"krate": map[string]any{
		"type": "stdio", "command": "npx", "args": []any{"--no", "krate", "mcp"},
	}}}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestMCPInstallAllowTasks(t *testing.T) {
	t.Parallel()

	// Flag absent: args are unchanged.
	plain := t.TempDir()
	if _, errs := installMCPConfigs(plain, mcpInstallOptions{}); len(errs) > 0 {
		t.Fatalf("install: %v", errs)
	}
	for _, rel := range []string{".mcp.json", ".cursor/mcp.json", ".vscode/mcp.json"} {
		data, err := os.ReadFile(filepath.Join(plain, filepath.FromSlash(rel)))
		if err != nil {
			t.Fatal(err)
		}
		if strings.Contains(string(data), "allow-tasks") {
			t.Errorf("%s mentions allow-tasks without the flag:\n%s", rel, data)
		}
	}

	// Flag present: every client gets the extra args, after the launcher args.
	dir := t.TempDir()
	opts := mcpInstallOptions{
		Command:    "npx",
		Args:       []string{"--no", "krate", "mcp"},
		AllowTasks: []string{"typecheck", "format", "typecheck"},
	}
	if _, errs := installMCPConfigs(dir, opts); len(errs) > 0 {
		t.Fatalf("install: %v", errs)
	}
	wantArgs := []any{"--no", "krate", "mcp", "--allow-tasks", "typecheck,format"}
	for _, c := range []struct{ rel, key string }{
		{".mcp.json", "mcpServers"},
		{".cursor/mcp.json", "mcpServers"},
		{".vscode/mcp.json", "servers"},
	} {
		got := readJSONMap(t, filepath.Join(dir, filepath.FromSlash(c.rel)))
		entry := got[c.key].(map[string]any)["krate"].(map[string]any)
		if !reflect.DeepEqual(entry["args"], wantArgs) {
			t.Errorf("%s args = %#v, want %#v", c.rel, entry["args"], wantArgs)
		}
	}
	if len(opts.Args) != 3 {
		t.Errorf("caller args mutated: %v", opts.Args)
	}

	// An entry that differs only by allow-tasks is a conflict; --force replaces it.
	plainOpts := mcpInstallOptions{Client: "claude", Command: "npx", Args: []string{"--no", "krate", "mcp"}}
	results, errs := installMCPConfigs(dir, plainOpts)
	if len(errs) > 0 || len(results) != 1 || results[0].Status != mcpInstallConflict {
		t.Fatalf("got %+v, %v; want conflict", results, errs)
	}
	plainOpts.Force = true
	results, errs = installMCPConfigs(dir, plainOpts)
	if len(errs) > 0 || results[0].Status != mcpInstallOverwritten {
		t.Fatalf("got %+v, %v; want overwritten", results, errs)
	}

	// A plain existing entry conflicts with a requested allow-tasks entry.
	results, errs = installMCPConfigs(plain, mcpInstallOptions{Client: "claude", AllowTasks: []string{"test"}})
	if len(errs) > 0 || results[0].Status != mcpInstallConflict {
		t.Fatalf("got %+v, %v; want conflict on existing plain entry", results, errs)
	}
}

func TestMCPInstallAllowTasksRejectsUnknown(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	_, errs := installMCPConfigs(dir, mcpInstallOptions{AllowTasks: []string{"typecheck", "rm"}})
	if len(errs) != 1 {
		t.Fatalf("got errs %v, want one", errs)
	}
	var d diag.Diagnostic
	if !errors.As(errs[0], &d) || !strings.Contains(d.Message, `"rm"`) || !strings.Contains(d.Hint, "typecheck") {
		t.Errorf("unexpected error: %#v", errs[0])
	}
	if _, err := os.Stat(filepath.Join(dir, ".mcp.json")); !os.IsNotExist(err) {
		t.Errorf("file written despite invalid task")
	}

	code, out := runKrate(t, "mcp", "install", dir, "--client", "claude", "--allow-tasks", "bogus")
	if code == 0 || !strings.Contains(out, "bogus") || !strings.Contains(out, "hint:") {
		t.Errorf("CLI unknown task: exit %d, out:\n%s", code, out)
	}
	code, out = runKrate(t, "mcp", "install", dir, "--client", "claude", "--allow-tasks", "typecheck", "--dry-run")
	if code != 0 || !strings.Contains(out, "would create") {
		t.Errorf("CLI valid task: exit %d, out:\n%s", code, out)
	}
}

func TestFormatMCPInstallErrorsFlagErrorHasNoLocation(t *testing.T) {
	out := formatMCPInstallErrors([]error{diag.Diagnostic{Message: `unknown task "bogus" for --allow-tasks`, Hint: "use a comma list of: typecheck"}})
	if strings.Contains(out, "0:0:") {
		t.Fatalf("flag error printed a location: %q", out)
	}
	if !strings.Contains(out, `unknown task "bogus"`) || !strings.Contains(out, "hint: use a comma list of: typecheck") {
		t.Fatalf("missing message or hint: %q", out)
	}
}
