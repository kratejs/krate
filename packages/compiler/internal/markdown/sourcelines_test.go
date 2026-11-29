package markdown

import (
	"strings"
	"testing"
)

func TestCompileSourceLines(t *testing.T) {
	t.Parallel()
	src := "---\ntitle: T\n---\n# Head\n\nA *b* c.\n\n> quote\n\n1. one\n2. two\n\n---\n"
	html := Compile(src, Config{}, Options{SourcePath: "src/pages/a.md"}).StaticHTML(Config{})
	for _, want := range []string{
		`<h1 data-krate-src="src/pages/a.md:4:1">Head</h1>`,
		`<p data-krate-src="src/pages/a.md:6:1">A <em>b</em> c.</p>`,
		`<p data-krate-src="src/pages/a.md:8:1">quote</p>`,
		`<ol data-krate-src="src/pages/a.md:10:1">`,
		`<li data-krate-src="src/pages/a.md:11:1">two</li>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in\n%s", want, html)
		}
	}
	if plain := Compile(src, Config{}, Options{}).StaticHTML(Config{}); strings.Contains(plain, "data-krate-src") {
		t.Errorf("marked without SourcePath:\n%s", plain)
	}
}
