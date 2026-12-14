package build

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// buildBaseDocsThemeSite builds a one-page docs site with the real
// @krate/base-docs-theme and returns the page HTML and all the CSS it wrote. The project lives inside examples/ so the
// theme and @krate/core resolve from its node_modules.
func buildBaseDocsThemeSite(t *testing.T) (html, css string) {
	t.Helper()
	repoRoot, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	examples := filepath.Join(repoRoot, "examples")
	if _, err := os.Stat(filepath.Join(examples, "node_modules", "@krate", "base-docs-theme")); err != nil {
		skipOrFail(t, "examples workspace is not installed: "+err.Error())
	}
	ensureRuntimeDist(t)
	root, err := os.MkdirTemp(examples, ".krate-docs-theme-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(root) })
	writeFileRel(t, root, "krate.config.ts", `import { defineConfig, docs } from '@krate/core';
import { baseDocsTheme } from '@krate/base-docs-theme';
export default defineConfig({
  pagesDir: "src/pages", outDir: "dist", minify: false,
  plugins: [docs({ contentDir: "src/content/docs", title: "T", theme: baseDocsTheme(), search: { enabled: false } })],
});
`)
	writeFileRel(t, root, "src/pages/index.tsx", `export default function Home() { return <main>Home</main>; }`)
	seedThemeIcons(t, root, filepath.Join(repoRoot, "packages", "base-docs-theme", "src"))
	writeFileRel(t, root, "src/content/docs/index.md", "---\ntitle: Welcome\n---\n\n# Welcome\n\n## Part\n\nText and `code`.\n")
	cfg, err := config.Load(root)
	if err != nil {
		t.Fatal(err)
	}
	if err := New(root, cfg).BuildAll(); err != nil {
		if strings.Contains(err.Error(), "api.iconify.design") {
			skipOrFail(t, "the docs theme icons need network access: "+err.Error())
		}
		t.Fatalf("BuildAll: %v", err)
	}
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "docs", "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	var sb strings.Builder
	_ = filepath.Walk(cfg.OutDir, func(p string, fi os.FileInfo, err error) error {
		if err == nil && !fi.IsDir() && strings.HasSuffix(p, ".css") {
			b, _ := os.ReadFile(p)
			sb.Write(b)
		}
		return nil
	})
	return string(data), sb.String()
}

var themeIconRe = regexp.MustCompile(`"([a-z0-9]+):([a-z0-9-]+)"`)

// seedThemeIcons writes a placeholder SVG into the project's icon cache for
// every set:name icon the theme or project config names, so the build avoids the
// Iconify API (which rate limits a test run that builds several sites).
func seedThemeIcons(t *testing.T, root, srcDir string) {
	t.Helper()
	entries, err := os.ReadDir(srcDir)
	if err != nil {
		t.Fatal(err)
	}
	for _, e := range entries {
		if !strings.HasSuffix(e.Name(), ".tsx") && e.Name() != "krate.config.ts" {
			continue
		}
		data, err := os.ReadFile(filepath.Join(srcDir, e.Name()))
		if err != nil {
			t.Fatal(err)
		}
		for _, m := range themeIconRe.FindAllStringSubmatch(string(data), -1) {
			rel := filepath.Join(".krate", "cache", "icons", m[1], m[2]+".svg")
			writeFileRel(t, root, rel, `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>`)
		}
	}
}

// declSelectors returns the selectors of the rules that declare prop: value.
func declSelectors(css, decl string) []string {
	var out []string
	re := regexp.MustCompile(`([^{}]*)\{[^{}]*` + regexp.QuoteMeta(decl))
	for _, m := range re.FindAllStringSubmatch(css, -1) {
		sel := strings.TrimSpace(m[1])
		if i := strings.LastIndex(sel, "*/"); i >= 0 {
			sel = strings.TrimSpace(sel[i+2:])
		}
		out = append(out, strings.Join(strings.Fields(sel), " "))
	}
	return out
}

// TestBaseDocsThemeTokensAndFonts checks the docs theme's tokens (layout,
// fonts, the --krate-* bridge) are declared on plain :root, never under a
// data-theme selector, so a design system mapping --krate-* at :root is not
// outranked; that the narrow-screen header is one row (no sticky contents
// bar, the page contents live in the drawer); and that the theme's fonts are
// still declared and preloaded.
func TestBaseDocsThemeTokensAndFonts(t *testing.T) {
	html, css := buildBaseDocsThemeSite(t)
	for _, decl := range []string{"--toc-bar-height: 0px", "--krate-primary: var(--color-action)", "--font-sans:"} {
		sels := declSelectors(css, decl)
		if len(sels) == 0 || sels[0] != ":root" || strings.Contains(strings.Join(sels, ","), "data-theme") {
			t.Errorf("%s is declared under %q, want :root and no data-theme selector", decl, sels)
		}
	}
	if strings.Contains(css, "--toc-bar-height: 48px") || strings.Contains(html, "toc-mobile-shell") {
		t.Error("narrow screens should not get a second sticky bar for the page contents")
	}
	if !strings.Contains(html, `class="sidebar-toc"`) || !strings.Contains(html, `href="#part"`) {
		t.Errorf("the drawer should list the page contents:\n%.2000s", html)
	}
	if !strings.Contains(html, `rel="preload"`) || !strings.Contains(html, "inter") {
		t.Errorf("the theme should preload its fonts:\n%.2000s", html)
	}
	if !strings.Contains(css, "'Inter Variable'") || !strings.Contains(css, "@font-face") {
		t.Error("the theme should declare its fonts")
	}
}
