package build

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

var (
	lineWrapperRe = regexp.MustCompile(`<span class="line[ "]`)
	markedLineRe  = regexp.MustCompile(`<span class="line hl">`)
)

// TestSyntaxHighlightPropWrapsEveryLine checks that a set highlight prop
// writes one line wrapper per line even when it marks no line (empty, zero,
// or past the end), and that a block without the prop stays bare, for both
// SyntaxHighlight and the Code component.
func TestSyntaxHighlightPropWrapsEveryLine(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, filepath.Join("src", "pages", "index.tsx"), `import { Code } from "@krate/components";
export default function P() {
	return (
		<main>
			<section id="none"><SyntaxHighlight lang="bash">{"a=1\nb=2"}</SyntaxHighlight></section>
			<section id="empty"><SyntaxHighlight lang="bash" highlight="">{"a=1\nb=2"}</SyntaxHighlight></section>
			<section id="zero"><SyntaxHighlight lang="bash" highlight="0">{"a=1\nb=2"}</SyntaxHighlight></section>
			<section id="past"><SyntaxHighlight lang="bash" highlight="99">{"a=1\nb=2"}</SyntaxHighlight></section>
			<section id="one"><SyntaxHighlight lang="bash" highlight="1">{"a=1\nb=2"}</SyntaxHighlight></section>
			<section id="codenone"><Code lang="bash">{"a=1\nb=2"}</Code></section>
			<section id="codeempty"><Code lang="bash" highlight="">{"a=1\nb=2"}</Code></section>
		</main>
	);
}
`)
	repo, err := repoRootPath()
	if err != nil {
		t.Skip(err)
	}
	seedThemeIcons(t, root, filepath.Join(repo, "packages", "components", "src", "code"))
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
	if err := New(root, cfg).BuildAll(); err != nil {
		t.Fatalf("build: %v", err)
	}
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	html := string(data)
	block := func(id string) string {
		i := strings.Index(html, `<section id="`+id+`">`)
		if i < 0 {
			t.Fatalf("no block %q in:\n%s", id, html)
		}
		rest := html[i:]
		return rest[:strings.Index(rest, "</section>")]
	}
	for _, id := range []string{"none", "codenone"} {
		b := block(id)
		if !strings.Contains(b, "a=") && !strings.Contains(b, ">a<") {
			t.Errorf("%s: code missing:\n%s", id, b)
		}
		if got := len(lineWrapperRe.FindAllString(b, -1)); got != 0 {
			t.Errorf("%s: a block without highlight should have no line wrappers, got %d:\n%s", id, got, b)
		}
	}
	for _, id := range []string{"empty", "zero", "past", "one", "codeempty"} {
		b := block(id)
		if got := len(lineWrapperRe.FindAllString(b, -1)); got != 2 {
			t.Errorf("%s: want 2 line wrappers, got %d:\n%s", id, got, b)
		}
		want := 0
		if id == "one" {
			want = 1
		}
		if got := len(markedLineRe.FindAllString(b, -1)); got != want {
			t.Errorf("%s: want %d marked lines, got %d:\n%s", id, want, got, b)
		}
	}
}
