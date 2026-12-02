package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// Fenced code in a page-level .mdx file renders as static highlighted HTML,
// like the same fence in a content collection entry, and ships no script.
func TestMdxPageFenceIsStatic(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/pages/index.mdx": "# Title\n\n```ts title=\"app.ts\"\nconst a = 1;\n```\n\n```js\nlet b = `x${a}`;\n```\n",
	})
	if js != "" || strings.Contains(html, "<script") {
		t.Fatalf("page must ship no script:\nHTML:\n%s\nJS:\n%s", html, js)
	}
	if strings.Contains(html, "krate-code-copy") {
		t.Errorf("fence must not render the copy button:\n%s", html)
	}
	for _, want := range []string{`class="chroma`, `<div class="krate-code-title">app.ts</div>`, `let`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
}

// With @krate/components installed the static fence still carries the code
// block stylesheet, and the page ships no script.
func TestMdxPageFenceStaticWithComponents(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.mdx", "```ts title=\"app.ts\"\nconst a = 1;\n```\n")
	repo, err := repoRootPath()
	if err != nil {
		t.Skip(err)
	}
	nm := filepath.Join(root, "node_modules", "@krate")
	if err := linkRuntimePackage(t, nm); err != nil {
		t.Skip(err)
	}
	if err := os.Symlink(filepath.Join(repo, "packages", "components"), filepath.Join(nm, "components")); err != nil {
		t.Skip(err)
	}
	cfg, err := config.Load(root)
	if err != nil {
		t.Fatal(err)
	}
	cfg.Minify = false
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("build: %v\n%s", err, out)
	}
	html := readOut(t, cfg.OutDir, "index.html")
	if js, _ := filepath.Glob(filepath.Join(cfg.OutDir, "index*.js")); len(js) > 0 || strings.Contains(html, "<script") {
		t.Fatalf("page must ship no script (%v):\n%s", js, html)
	}
	css := readOutput(t, cfg, "*.css")
	if !strings.Contains(css, ".krate-code-block") {
		t.Errorf("code block CSS missing (%d bytes)", len(css))
	}
}
