package main

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func TestMCPInstallDefaultsKeepThreeClients(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	if _, errs := installMCPConfigs(dir, mcpInstallOptions{Home: t.TempDir()}); len(errs) > 0 {
		t.Fatal(errs)
	}
	for _, rel := range []string{"opencode.json", ".gemini", ".codex"} {
		if _, err := os.Stat(filepath.Join(dir, rel)); !os.IsNotExist(err) {
			t.Errorf("%s created by default", rel)
		}
	}
}

func TestMCPInstallAllAndListSelection(t *testing.T) {
	t.Parallel()
	home := t.TempDir()
	dir := t.TempDir()
	results, errs := installMCPConfigs(dir, mcpInstallOptions{Client: "all", Home: home})
	if len(errs) > 0 {
		t.Fatal(errs)
	}
	if len(results) != 6 {
		t.Fatalf("all: got %d results, want 6 project clients", len(results))
	}
	if _, err := os.Stat(filepath.Join(home, ".codeium")); !os.IsNotExist(err) {
		t.Error("all must not write user-level windsurf config")
	}

	results, errs = installMCPConfigs(t.TempDir(), mcpInstallOptions{Client: "gemini,opencode,gemini", Home: home})
	if len(errs) > 0 || len(results) != 2 {
		t.Fatalf("list: %+v %v", results, errs)
	}
	if _, errs = installMCPConfigs(t.TempDir(), mcpInstallOptions{Client: "gemini,nope"}); len(errs) == 0 {
		t.Error("expected error for unknown client in list")
	}
}

func TestMCPInstallGemini(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	opts := mcpInstallOptions{Client: "gemini", Command: "cmd", Args: []string{"/c", "npx", "--no", "krate", "mcp"}, AllowTasks: []string{"test"}}
	if _, errs := installMCPConfigs(dir, opts); len(errs) > 0 {
		t.Fatal(errs)
	}
	want := map[string]any{"mcpServers": map[string]any{"krate": map[string]any{
		"command": "cmd", "args": []any{"/c", "npx", "--no", "krate", "mcp", "--allow-tasks", "test"},
	}}}
	got := readJSONMap(t, filepath.Join(dir, ".gemini", "settings.json"))
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got %#v\nwant %#v", got, want)
	}

	merge := t.TempDir()
	writeTestFile(t, filepath.Join(merge, ".gemini", "settings.json"),
		`{"theme":"dark","mcpServers":{"other":{"command":"x"}}}`)
	results, errs := installMCPConfigs(merge, mcpInstallOptions{Client: "gemini"})
	if len(errs) > 0 || results[0].Status != mcpInstallUpdated {
		t.Fatalf("%+v %v", results, errs)
	}
	m := readJSONMap(t, filepath.Join(merge, ".gemini", "settings.json"))
	servers := m["mcpServers"].(map[string]any)
	if m["theme"] != "dark" || servers["other"] == nil || servers["krate"] == nil {
		t.Errorf("merge lost data: %#v", m)
	}
}

func TestMCPInstallOpenCode(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	opts := mcpInstallOptions{Client: "opencode", Command: "npx", Args: []string{"--no", "krate", "mcp"}, AllowTasks: []string{"dev", "test"}}
	if _, errs := installMCPConfigs(dir, opts); len(errs) > 0 {
		t.Fatal(errs)
	}
	want := map[string]any{"mcp": map[string]any{"servers": map[string]any{"krate": map[string]any{
		"type": "local", "command": []any{"npx", "--no", "krate", "mcp", "--allow-tasks", "dev,test"},
	}}}}
	got := readJSONMap(t, filepath.Join(dir, "opencode.json"))
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got %#v\nwant %#v", got, want)
	}

	merge := t.TempDir()
	writeTestFile(t, filepath.Join(merge, "opencode.json"),
		`{"$schema":"https://opencode.ai/config.json","model":"m","mcp":{"timeout":5,"servers":{"other":{"type":"local","command":["x"]}}}}`)
	results, errs := installMCPConfigs(merge, mcpInstallOptions{Client: "opencode"})
	if len(errs) > 0 || results[0].Status != mcpInstallUpdated {
		t.Fatalf("%+v %v", results, errs)
	}
	m := readJSONMap(t, filepath.Join(merge, "opencode.json"))
	mcp := m["mcp"].(map[string]any)
	servers := mcp["servers"].(map[string]any)
	if m["model"] != "m" || m["$schema"] == nil || mcp["timeout"] == nil || servers["other"] == nil || servers["krate"] == nil {
		t.Errorf("merge lost data: %#v", m)
	}

	// A differing entry conflicts without --force and is replaced with it.
	results, _ = installMCPConfigs(merge, mcpInstallOptions{Client: "opencode", Command: "npx", Args: []string{"krate", "mcp"}})
	if results[0].Status != mcpInstallConflict {
		t.Errorf("got %q, want conflict", results[0].Status)
	}
	results, _ = installMCPConfigs(merge, mcpInstallOptions{Client: "opencode", Command: "npx", Args: []string{"krate", "mcp"}, Force: true})
	if results[0].Status != mcpInstallOverwritten {
		t.Errorf("got %q, want overwritten", results[0].Status)
	}

	// "mcp" that is not an object is reported, not clobbered.
	bad := t.TempDir()
	writeTestFile(t, filepath.Join(bad, "opencode.json"), `{"mcp":[]}`)
	if _, errs := installMCPConfigs(bad, mcpInstallOptions{Client: "opencode"}); len(errs) == 0 {
		t.Error("expected error for non-object mcp key")
	}
}

func TestMCPInstallWindsurfUserLevel(t *testing.T) {
	t.Parallel()
	home := t.TempDir()
	project := t.TempDir()
	opts := mcpInstallOptions{Client: "windsurf", Home: home, Command: "cmd", Args: []string{"/c", "npx", "--no", "krate", "mcp"}}

	opts.DryRun = true
	results, errs := installMCPConfigs(project, opts)
	if len(errs) > 0 || results[0].Status != mcpInstallCreated || results[0].Display != "~/.codeium/windsurf/mcp_config.json" {
		t.Fatalf("%+v %v", results, errs)
	}
	cfg := filepath.Join(home, ".codeium", "windsurf", "mcp_config.json")
	if _, err := os.Stat(cfg); !os.IsNotExist(err) {
		t.Fatal("dry run wrote the file")
	}

	// Merge into an existing user file, keeping other servers.
	writeTestFile(t, cfg, `{"mcpServers":{"other":{"command":"x"}},"extra":1}`)
	opts.DryRun = false
	if _, errs = installMCPConfigs(project, opts); len(errs) > 0 {
		t.Fatal(errs)
	}
	m := readJSONMap(t, cfg)
	servers := m["mcpServers"].(map[string]any)
	if m["extra"] == nil || servers["other"] == nil {
		t.Errorf("merge lost data: %#v", m)
	}
	entry := servers["krate"].(map[string]any)
	if entry["command"] != "cmd" {
		t.Errorf("entry = %#v", entry)
	}
	if _, err := os.Stat(filepath.Join(project, ".codeium")); !os.IsNotExist(err) {
		t.Error("windsurf wrote into the project")
	}

	// Invalid user JSON is never overwritten.
	writeTestFile(t, cfg, "{bad")
	if _, errs = installMCPConfigs(project, opts); len(errs) == 0 {
		t.Error("expected error for invalid JSON")
	}
	if data, _ := os.ReadFile(cfg); string(data) != "{bad" {
		t.Errorf("invalid file modified: %q", data)
	}
}

func TestMCPInstallCodexTOML(t *testing.T) {
	t.Parallel()

	// Fresh write, with the Windows launcher and --allow-tasks.
	dir := t.TempDir()
	opts := mcpInstallOptions{Client: "codex", Command: "cmd", Args: []string{"/c", "npx", "--no", "krate", "mcp"}, AllowTasks: []string{"test"}}
	if _, errs := installMCPConfigs(dir, opts); len(errs) > 0 {
		t.Fatal(errs)
	}
	path := filepath.Join(dir, ".codex", "config.toml")
	data, _ := os.ReadFile(path)
	want := "[mcp_servers.krate]\ncommand = \"cmd\"\nargs = [\"/c\", \"npx\", \"--no\", \"krate\", \"mcp\", \"--allow-tasks\", \"test\"]\n"
	if string(data) != want {
		t.Errorf("got:\n%s\nwant:\n%s", data, want)
	}
	results, _ := installMCPConfigs(dir, opts)
	if results[0].Status != mcpInstallUnchanged {
		t.Errorf("rerun: %q", results[0].Status)
	}

	// Merge: other tables and comments survive, krate is appended.
	existing := "# my config\nmodel = \"o3\"\n\n[mcp_servers.other]\ncommand = \"x\"\n\n[mcp_servers.other.env]\nK = \"v\"\n"
	merge := t.TempDir()
	mpath := filepath.Join(merge, ".codex", "config.toml")
	writeTestFile(t, mpath, existing)
	results, errs := installMCPConfigs(merge, mcpInstallOptions{Client: "codex"})
	if len(errs) > 0 || results[0].Status != mcpInstallUpdated {
		t.Fatalf("%+v %v", results, errs)
	}
	got, _ := os.ReadFile(mpath)
	if !strings.HasPrefix(string(got), existing) || !strings.HasSuffix(string(got), "[mcp_servers.krate]\ncommand = \"krate\"\nargs = [\"mcp\"]\n") {
		t.Errorf("merge result:\n%s", got)
	}

	// A differing krate table in the middle conflicts; --force replaces only it.
	mid := t.TempDir()
	midPath := filepath.Join(mid, ".codex", "config.toml")
	writeTestFile(t, midPath, "[mcp_servers.krate]\ncommand = \"old\"\nargs = []\n\n[mcp_servers.krate.env]\nA = \"b\"\n\n[profiles.x]\nmodel = \"m\"\n")
	results, _ = installMCPConfigs(mid, mcpInstallOptions{Client: "codex"})
	if results[0].Status != mcpInstallConflict {
		t.Fatalf("got %q, want conflict", results[0].Status)
	}
	results, errs = installMCPConfigs(mid, mcpInstallOptions{Client: "codex", Force: true})
	if len(errs) > 0 || results[0].Status != mcpInstallOverwritten {
		t.Fatalf("%+v %v", results, errs)
	}
	got, _ = os.ReadFile(midPath)
	wantMid := "[mcp_servers.krate]\ncommand = \"krate\"\nargs = [\"mcp\"]\n\n[profiles.x]\nmodel = \"m\"\n"
	if string(got) != wantMid {
		t.Errorf("force result:\n%s\nwant:\n%s", got, wantMid)
	}

	// Forms that cannot be merged line by line print a snippet and write nothing.
	for name, content := range map[string]string{
		"inline":    "mcp_servers = { other = { command = \"x\" } }\n",
		"bare":      "[mcp_servers]\nother = { command = \"x\" }\n",
		"multiline": "notes = \"\"\"\n[mcp_servers.krate]\n\"\"\"\n",
	} {
		d := t.TempDir()
		p := filepath.Join(d, ".codex", "config.toml")
		writeTestFile(t, p, content)
		results, errs = installMCPConfigs(d, mcpInstallOptions{Client: "codex", Force: true})
		if len(errs) > 0 || results[0].Status != mcpInstallSnippet || !strings.Contains(results[0].Snippet, "[mcp_servers.krate]") {
			t.Errorf("%s: %+v %v", name, results, errs)
		}
		if after, _ := os.ReadFile(p); string(after) != content {
			t.Errorf("%s: file modified: %q", name, after)
		}
	}
}

func TestMCPInstallSnippetOutput(t *testing.T) {
	t.Parallel()
	var b strings.Builder
	printMCPInstallResults(&b, []mcpInstallResult{{
		Client: "codex", Display: ".codex/config.toml", Status: mcpInstallSnippet,
		Snippet: "[mcp_servers.krate]\ncommand = \"krate\"\n",
	}}, false)
	if !strings.Contains(b.String(), "add this by hand") || !strings.Contains(b.String(), "      command = \"krate\"") {
		t.Errorf("output:\n%s", b.String())
	}
}
