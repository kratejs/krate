package mcp

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/kratedocs"
)

// MCP requires structuredContent to be a JSON object; Claude Code rejects the
// whole tool result otherwise.
func TestStructuredContentIsAlwaysAnObject(t *testing.T) {
	for _, v := range []any{[]string{"a"}, "text", 3, map[string]any{"ok": true}} {
		raw, _ := json.Marshal(structuredObject(v))
		if raw[0] != '{' {
			t.Fatalf("structuredObject(%v) = %s, want a JSON object", v, raw)
		}
	}

	svc := newTestService(t, map[string]string{
		"src/pages/index.tsx": "export default function Home() { return <h1>Home</h1>; }\n",
		"src/pages/about.tsx": "export default function About() { return <h1>About</h1>; }\n",
	})
	resps := serve(t, svc,
		call("list_routes", map[string]any{}),
		call("search_docs", map[string]any{"query": "routing"}),
		call("search_docs", map[string]any{"query": "zzzqqqxxnotaword"}),
	)
	if len(resps) != 3 {
		t.Fatalf("got %d responses, want 3", len(resps))
	}
	for i, resp := range resps {
		result, _ := resp["result"].(map[string]any)
		if result == nil {
			t.Fatalf("response %d has no result: %v", i, resp)
		}
		if _, ok := result["structuredContent"].(map[string]any); !ok {
			t.Fatalf("response %d structuredContent is not an object: %T", i, result["structuredContent"])
		}
	}
	routes := resps[0]["result"].(map[string]any)["structuredContent"].(map[string]any)
	if n, _ := routes["count"].(float64); n != 2 {
		t.Fatalf("list_routes count = %v, want 2", routes["count"])
	}
}

func TestSearchDocsFullIsBoundedAndSlugReadsAPage(t *testing.T) {
	if kratedocs.Count() == 0 {
		t.Skip("framework docs not synced (run node scripts/sync-krate-docs.mjs)")
	}
	svc := newTestService(t, nil)
	out, res := invoke(t, svc, "search_docs", map[string]any{"query": "server actions use server form", "full": true, "limit": 8})
	if res.IsError {
		t.Fatalf("search_docs error: %v", res.Content)
	}
	if n := len(res.Content[0].Text); n > 40000 {
		t.Fatalf("full search returned %d bytes, want a bounded result", n)
	}
	hits := list(t, out, "results")
	if len(hits) == 0 {
		t.Fatal("no results")
	}
	slug, _ := asMap(hits[0])["slug"].(string)
	page, res := invoke(t, svc, "search_docs", map[string]any{"slug": slug})
	if res.IsError {
		t.Fatalf("reading slug %q: %v", slug, res.Content)
	}
	if c, _ := page["content"].(string); c == "" {
		t.Fatalf("slug %q returned no content: %v", slug, page)
	}
	_, res = invoke(t, svc, "search_docs", map[string]any{"slug": "no/such-page"})
	if !res.IsError {
		t.Fatal("unknown slug should be an error")
	}
}

func TestBatchEditTwoEditsToTheSameFile(t *testing.T) {
	svc := newTestService(t, map[string]string{
		"src/pages/index.tsx": "import A from './a';\nexport default function Home() { return <A />; }\n",
	})
	_, res := invoke(t, svc, "batch_edit", map[string]any{
		"apply": true,
		"edits": []any{
			map[string]any{"path": "src/pages/index.tsx", "find": "import A from './a';", "replace": "import B from './b';"},
			map[string]any{"path": "src/pages/index.tsx", "find": "<A />", "replace": "<B />"},
		},
	})
	if res.IsError {
		t.Fatalf("batch_edit error: %v", res.Content)
	}
	got, _ := os.ReadFile(filepath.Join(svc.root, "src/pages/index.tsx"))
	if !strings.Contains(string(got), "import B from './b';") || !strings.Contains(string(got), "<B />") {
		t.Fatalf("both edits should apply, got:\n%s", got)
	}
}
