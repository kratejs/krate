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

func TestMigrateNextjsListedOnlyInNextProjects(t *testing.T) {
	page := "export default function Home() { return <h1>Home</h1>; }\n"

	plain := newTestService(t, map[string]string{"src/pages/index.tsx": page})
	names, instructions := listedTools(t, plain)
	if names["migrate_nextjs"] || !strings.Contains(instructions, "migrate_nextjs") {
		t.Errorf("plain project: listed=%v instructions=%q", names["migrate_nextjs"], instructions)
	}
	if strings.Contains(instructions, "has a Next.js setup") {
		t.Error("plain project instructions mention a Next.js setup")
	}

	for name, files := range map[string]map[string]string{
		"next.config": {"src/pages/index.tsx": page, "next.config.mjs": "export default {}\n"},
		"dependency":  {"src/pages/index.tsx": page, "package.json": `{"dependencies":{"next":"15.0.0"}}`},
	} {
		svc := newTestService(t, files)
		names, instructions := listedTools(t, svc)
		if !names["migrate_nextjs"] {
			t.Errorf("%s: migrate_nextjs not listed", name)
		}
		if !strings.Contains(instructions, "has a Next.js setup") || strings.Contains(instructions, "krate mcp --tools all: migrate_nextjs") {
			t.Errorf("%s: instructions = %q", name, instructions)
		}
		if names["get_history"] {
			t.Errorf("%s: other non-core tools must stay hidden", name)
		}
	}
}

func TestMigrateNextjsReturnsPreflight(t *testing.T) {
	svc := newTestService(t, map[string]string{
		"next.config.mjs":    "export default {}\n",
		"package.json":       `{"dependencies":{"next":"15.0.0","react":"19.0.0"}}`,
		"app/layout.tsx":     "export default function L({children}:{children:React.ReactNode}){return <html><body>{children}</body></html>}\n",
		"app/page.tsx":       "export default function P(){return <h1>Hi</h1>}\n",
		"app/about/page.tsx": "export default function A(){return <p>About</p>}\n",
	})
	data, res := invoke(t, svc, "migrate_nextjs", map[string]any{})
	if res.IsError {
		t.Fatalf("error: %v", res.Content)
	}
	pf, ok := data["preflight"].(map[string]any)
	if !ok {
		t.Fatalf("no preflight object in %v", data)
	}
	routes := asMap(pf["routes"])
	if routes["total"].(float64) < 2 {
		t.Errorf("preflight routes = %v", routes)
	}
	if _, ok := asMap(pf["files"])["total"]; !ok {
		t.Errorf("preflight files = %v", pf["files"])
	}
	text, _ := data["preflightText"].(string)
	if !strings.Contains(text, "Routes:") && !strings.Contains(text, "routes") {
		t.Errorf("preflightText = %q", text)
	}
	if data["fileCount"] == nil || data["apply"] == nil {
		t.Error("existing fields missing")
	}
}
