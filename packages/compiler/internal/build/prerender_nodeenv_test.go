package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// TestPrerenderRunsAsProduction: build-time code that renders an async page
// sees NODE_ENV=production when the shell does not set it, including a module
// that reads it once at load, as `next build` does.
func TestPrerenderRunsAsProduction(t *testing.T) {
	t.Setenv("NODE_ENV", "")
	if err := os.Unsetenv("NODE_ENV"); err != nil {
		t.Fatal(err)
	}
	b, root := setupPrerenderProject(t, map[string]string{
		"src/lib/mode.ts": `const isProduction = process.env.NODE_ENV === "production";
export function mode() { return isProduction ? "mode-prod" : "mode-other"; }`,
		"src/pages/items/[id].tsx": `import { mode } from "../../lib/mode";
export async function generateStaticParams() { return [{ id: "a" }]; }
export default async function Item() {
  return <main><p>{String(process.env.NODE_ENV)}</p><p>{mode()}</p></main>;
}`,
	}, false)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	raw, err := os.ReadFile(filepath.Join(root, "dist", "items", "a", "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	html := string(raw)
	if !strings.Contains(html, "<p>production</p>") || !strings.Contains(html, "mode-prod") {
		t.Errorf("prerendered page should see NODE_ENV=production:\n%s", html)
	}
}
