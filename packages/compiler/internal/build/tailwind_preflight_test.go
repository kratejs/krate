package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// buildPreflightProject builds a one-page Tailwind project whose stylesheet
// is css and returns everything it shipped as CSS.
func buildPreflightProject(t *testing.T, css string, tune func(*config.Config)) string {
	t.Helper()
	root := t.TempDir()
	pagesDir := filepath.Join(root, "src", "pages")
	for p, c := range map[string]string{
		filepath.Join(pagesDir, "index.tsx"): "import \"./site.css\";\nexport default function P() { return <p class=\"p-4\">hi</p>; }\n",
		filepath.Join(pagesDir, "site.css"):  css,
	} {
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(c), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	cfg := config.Default()
	cfg.PagesDir = pagesDir
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Tailwind.Enabled = true
	if tune != nil {
		tune(cfg)
	}
	if logged, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, logged)
	}
	return readAllCSS(t, cfg.OutDir)
}

const preflightMarker = "::file-selector-button"

func TestTailwindPreflightFollowsSelectedParts(t *testing.T) {
	t.Parallel()
	cases := []struct {
		name    string
		css     string
		tune    func(*config.Config)
		preflig bool
	}{
		{"v3 without base", "@tailwind components;\n@tailwind utilities;\nbody{margin:1px}\n", nil, false},
		{"v3 with base", "@tailwind base;\n@tailwind components;\n@tailwind utilities;\n", nil, true},
		{"v4 whole import", "@import \"tailwindcss\";\n", nil, true},
		{"v4 parts without preflight", "@import \"tailwindcss/theme\";\n@import \"tailwindcss/utilities\";\n", nil, false},
		{"v4 parts with preflight", "@import \"tailwindcss/theme\";\n@import \"tailwindcss/preflight\";\n@import \"tailwindcss/utilities\";\n", nil, true},
		{"no tailwind directive", "body{margin:1px}\n", nil, true},
		{"explicit preflight true", "@tailwind utilities;\n", func(c *config.Config) {
			c.Tailwind.Preflight = true
			c.Tailwind.PreflightSet = true
		}, true},
		{"explicit preflight false", "@tailwind base;\n@tailwind utilities;\n", func(c *config.Config) {
			c.Tailwind.Preflight = false
			c.Tailwind.PreflightSet = true
		}, false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			all := buildPreflightProject(t, tc.css, tc.tune)
			if got := strings.Contains(all, preflightMarker); got != tc.preflig {
				t.Errorf("preflight present = %v, want %v:\n%s", got, tc.preflig, all)
			}
			if !strings.Contains(all, ".p-4") {
				t.Errorf("utilities missing:\n%s", all)
			}
		})
	}
}
