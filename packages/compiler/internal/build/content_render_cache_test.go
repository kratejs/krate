package build

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func TestContentRenderReusesOnlyUnchangedMarkdown(t *testing.T) {
	root := t.TempDir()
	cfg := contentConfigFor(root, map[string]any{"title": "string"})
	b := New(root, cfg)
	b.DevMode = true
	put := func(name, body string) {
		t.Helper()
		writeFileRel(t, root, "content/blog/"+name, "---\ntitle: Title\n---\n"+body)
	}
	put("a.md", "# First")
	put("b.md", "Unchanged")
	put("with-image.md", "![test](./missing.png)")
	put("dynamic.mdx", "**dynamic**")
	check := func(want int) {
		t.Helper()
		r := b.prepareContent()
		cold := New(root, cfg)
		s := cold.prepareContent()
		if len(s.Validation) > 0 || len(r.Validation) > 0 || !reflect.DeepEqual(cold.contentCollections, b.contentCollections) {
			t.Fatalf("cold and warm differ, warnings %v, errors %v", r.Warnings, r.Validation)
		}
		if got := b.devContent.reused; got != want {
			t.Fatalf("reused %d entries, want %d", got, want)
		}
	}
	check(0)
	check(2)
	put("a.md", "# Other")
	writeFileRel(t, root, "content/blog/missing.png", "new image")
	b.devContent.reconcile(128)
	check(1)
	if !strings.Contains(b.contentCollections["blog"][0].HTML, "Other") {
		t.Fatal("reported edit reused stale Markdown")
	}
	b.Cfg.Markdown.HeadingAnchors = !b.Cfg.Markdown.HeadingAnchors
	check(0)
	if err := os.Remove(filepath.Join(root, "content/blog/b.md")); err != nil {
		t.Fatal(err)
	}
	check(1)
	if len(b.devContent.rendered) != 1 {
		t.Fatal("retained deleted document")
	}
	put("a.md", "---")
	check(0)
	writeFileRel(t, root, "content/blog/a.md", "---\ntitle: 77\n---\ninvalid")
	if len(b.prepareContent().Validation) == 0 {
		t.Fatal("schema validation was skipped")
	}
	if len(b.prepareContent().Validation) == 0 {
		t.Fatal("cached HTML suppressed schema validation")
	}
	b.Cfg.Content = nil
	b.prepareContent()
	if b.contentCollections != nil || b.devContent != nil {
		t.Fatal("kept removed collection")
	}
}
