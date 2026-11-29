package mcp

import (
	"strings"
	"testing"
)

func listedTools(t *testing.T, svc *Service) (map[string]bool, string) {
	t.Helper()
	resps := serve(t, svc,
		`{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}`,
		`{"jsonrpc":"2.0","id":2,"method":"tools/list"}`,
	)
	instructions, _ := asMap(resps[0]["result"])["instructions"].(string)
	names := map[string]bool{}
	for _, tl := range asMap(resps[1]["result"])["tools"].([]any) {
		names[asMap(tl)["name"].(string)] = true
	}
	return names, instructions
}

func TestCoreProfileHidesExtrasAndDisabledGatedTools(t *testing.T) {
	svc := newTestService(t, map[string]string{"src/pages/index.tsx": "export default function Home() { return <h1>Home</h1>; }\n"})
	names, instructions := listedTools(t, svc)
	for _, hidden := range []string{"get_history", "upgrade", "migrate_nextjs", "browser_eval", "page_check", "dev_server", "typecheck"} {
		if names[hidden] {
			t.Errorf("core profile lists %s", hidden)
		}
		if !strings.Contains(instructions, hidden) {
			t.Errorf("instructions do not mention unlisted %s", hidden)
		}
	}
	for _, listed := range []string{"list_routes", "search_docs", "edit_file", "build", "git_diff", "why_hydrated"} {
		if !names[listed] {
			t.Errorf("core profile lacks %s", listed)
		}
	}
	// Unlisted tools stay callable and explain how to enable them.
	_, res := invoke(t, svc, "browser_eval", map[string]any{"route": "/", "expression": "1"})
	if !res.IsError || !strings.Contains(res.Content[0].Text, "--allow-tasks browser") {
		t.Fatalf("browser_eval refusal = %v", res.Content)
	}
}

func TestAllProfileAndAllowTasksListMore(t *testing.T) {
	root := t.TempDir()
	writeFile(t, root, "src/pages/index.tsx", "export default function Home() { return <h1>Home</h1>; }\n")
	svc := newTestService(t, nil)
	svc.root = root
	svc.toolsOption = "all"
	svc.extraTasks = []string{"browser"}
	names, _ := listedTools(t, svc)
	for _, want := range []string{"get_history", "upgrade", "browser_eval", "page_check"} {
		if !names[want] {
			t.Errorf("--tools all --allow-tasks browser does not list %s", want)
		}
	}
	if names["dev_server"] {
		t.Error("dev_server listed without the dev task")
	}
}
