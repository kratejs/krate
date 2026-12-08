package css

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestExecuteTailwindConfigInProcess(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "helper.ts"), []byte("export const brand = { 500: '#123456' };\n"), 0644); err != nil {
		t.Fatal(err)
	}
	src := `import { brand } from './helper';
export default { darkMode: 'class', theme: { colors: { brand } } };
`
	if err := os.WriteFile(filepath.Join(dir, "tailwind.config.ts"), []byte(src), 0644); err != nil {
		t.Fatal(err)
	}

	// ExecuteConfig forces the in-process (esbuild + QuickJS) path over the static parser.
	cfg := LoadTailwindConfigWithOptions(dir, TailwindOptions{ExecuteConfig: true})
	if cfg.Theme.DarkMode != "class" {
		t.Errorf("darkMode = %q, want class", cfg.Theme.DarkMode)
	}
	if got := cfg.Theme.Colors["brand"]["500"]; got != "#123456" {
		t.Errorf("imported color not resolved: brand.500 = %q (colors=%v)", got, cfg.Theme.Colors)
	}
}

func TestPreflightWithoutClasses(t *testing.T) {
	root := t.TempDir()
	res, err := GenerateTailwindDirectives(root, nil, TailwindOptions{Preflight: true}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(res.CSS, "@layer base{") || !strings.Contains(res.CSS, "border:0 solid") && !strings.Contains(res.CSS, "border: 0 solid") {
		t.Errorf("a project without classes got no preflight:\n%s", res.CSS)
	}
	res, err = GenerateTailwindDirectives(root, nil, TailwindOptions{}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if res.CSS != "" {
		t.Errorf("preflight off and no classes should give an empty sheet, got:\n%s", res.CSS)
	}
}

// TestExtendColorsMergesDefaultPalette: theme.extend.colors.blue adds shades
// to the built-in blue scale instead of replacing it, in both config paths.
func TestExtendColorsMergesDefaultPalette(t *testing.T) {
	src := "export default { theme: { extend: { colors: { blue: { 400: '#2589FE', 550: '#0070F3' } } } } };\n"
	for _, exec := range []bool{false, true} {
		dir := t.TempDir()
		if err := os.WriteFile(filepath.Join(dir, "tailwind.config.ts"), []byte(src), 0644); err != nil {
			t.Fatal(err)
		}
		cfg := LoadTailwindConfigWithOptions(dir, TailwindOptions{ExecuteConfig: exec})
		g := &TailwindGenerator{Theme: DefaultTailwindTheme()}
		g.MergeConfig(cfg)
		blue := g.Theme.Colors["blue"]
		if blue["550"] != "#0070F3" || blue["400"] != "#2589FE" {
			t.Errorf("exec=%v: extended shades missing: %v", exec, blue)
		}
		if blue["300"] == "" || blue["700"] == "" {
			t.Errorf("exec=%v: default blue shades were dropped: %v", exec, blue)
		}
		if DefaultTailwindTheme().Colors["blue"]["550"] != "" {
			t.Errorf("exec=%v: default palette was mutated", exec)
		}
	}
}

func TestStaticTailwindConfigIgnoresComments(t *testing.T) {
	dir := t.TempDir()
	src := `export default {
  // darkMode: 'class',
  theme: {
    extend: {
      colors: {
        // The brand's palette differs from the default
        brand: { 500: '#112233' },
        /* a block comment, with a quote ' and a "pair" */
        accent: { 500: '#445566' }, // trailing note: don't drop me
        url: { 500: 'http://example.com/a//b' },
      },
    },
  },
};
`
	path := filepath.Join(dir, "tailwind.config.ts")
	if err := os.WriteFile(path, []byte(src), 0644); err != nil {
		t.Fatal(err)
	}
	cfg, ok := ParseTailwindConfigStatic(path)
	if !ok {
		t.Fatal("static parse failed")
	}
	for name, want := range map[string]string{"brand": "#112233", "accent": "#445566", "url": "http://example.com/a//b"} {
		if got := cfg.Theme.Colors[name]["500"]; got != want {
			t.Errorf("colors.%s.500 = %q, want %q", name, got, want)
		}
	}
	if cfg.Theme.DarkMode == "class" {
		t.Errorf("a commented-out darkMode was applied")
	}
}
