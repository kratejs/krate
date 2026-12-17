package main

import (
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// writeGolden highlights every file of corpus/<lang>/ with chroma as the Go
// compiler does (plain, and with lines 2,4-5 marked) and writes the HTML to
// golden/<lang>/<file>.html and .lines.html, plus theme CSS for a few
// light and dark pairs.
func writeGolden(golden, corpus string) error {
	if corpus != "" {
		langs, err := os.ReadDir(corpus)
		if err != nil {
			return err
		}
		for _, l := range langs {
			if !l.IsDir() {
				continue
			}
			lang := l.Name()
			files, err := os.ReadDir(filepath.Join(corpus, lang))
			if err != nil {
				return err
			}
			dir := filepath.Join(golden, lang)
			if err := os.MkdirAll(dir, 0o755); err != nil {
				return err
			}
			for _, f := range files {
				data, err := os.ReadFile(filepath.Join(corpus, lang, f.Name()))
				if err != nil {
					return err
				}
				code := strings.TrimRight(string(data), "\n")
				plain := HighlightBlock(code, NormalizeLanguage(lang), DefaultLightTheme, "", false)
				lines := HighlightBlock(code, NormalizeLanguage(lang), DefaultLightTheme, "2,4-5", true)
				if err := os.WriteFile(filepath.Join(dir, f.Name()+".html"), []byte(plain), 0o644); err != nil {
					return err
				}
				if err := os.WriteFile(filepath.Join(dir, f.Name()+".lines.html"), []byte(lines), 0o644); err != nil {
					return err
				}
			}
		}
	}
	pairs := [][2]string{
		{"", ""},
		{"github", "github"},
		{"dracula", "monokai"},
		{"solarized-light", "nord"},
	}
	var names []string
	for _, p := range pairs {
		t, _ := ResolveTheme(p[0], p[1])
		name := fmt.Sprintf("theme-%s-%s.css", t.Light, t.Dark)
		names = append(names, name)
		if err := os.WriteFile(filepath.Join(golden, name), []byte(ThemeCSS(t)), 0o644); err != nil {
			return err
		}
	}
	sort.Strings(names)
	return nil
}
