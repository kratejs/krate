package build

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/content"
)

func contentConfigFor(root string, schema map[string]any) *config.Config {
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Content = map[string]any{"blog": map[string]any{"dir": "content/blog", "schema": schema}}
	return cfg
}

func TestUnfoldableCollectionChainDoesNotShipDrafts(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.tsx", `import { getCollection } from "krate/content";
import { createSignal } from "@krate/runtime";

export default function Home() {
  const [tag, setTag] = createSignal("a");
  const posts = getCollection("blog").filter((p) => p.data.tag === tag());
  return (
    <main>
      <button onClick={() => setTag("b")}>b</button>
      <ul>{posts.map((p) => <li>{p.data.title}</li>)}</ul>
    </main>
  );
}
`)
	writeFileRel(t, root, "content/blog/hello.md", "---\ntitle: Hello\ntag: a\n---\nPUBLICBODYMARK\n")
	writeFileRel(t, root, "content/blog/secret.md", "---\ntitle: Secret\ntag: b\ndraft: true\n---\nDRAFTSECRETMARK\n")
	cfg := contentConfigFor(root, map[string]any{"title": "string", "tag": "string?", "draft": "boolean?"})
	out, err := captureBuild(New(root, cfg))
	if err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	var js string
	_ = filepath.WalkDir(cfg.OutDir, func(p string, d os.DirEntry, err error) error {
		if err == nil && !d.IsDir() && strings.HasSuffix(p, ".js") {
			data, _ := os.ReadFile(p)
			js += string(data)
		}
		return nil
	})
	if !strings.Contains(out, "src/pages/index.tsx:6:") || !strings.Contains(out, "KR8810") || !strings.Contains(out, "draft entries included: 1") {
		t.Errorf("expected a located KR8810 warning:\n%s", out)
	}
	for _, bad := range []string{"DRAFTSECRETMARK", "PUBLICBODYMARK"} {
		if strings.Contains(js, bad) {
			t.Errorf("%s shipped to the browser", bad)
		}
	}
}

// TestCollectionEntryHTMLGetsBasePath checks root-relative links and images
// in a collection entry's html get the base path, as in Markdown pages.
func TestCollectionEntryHTMLGetsBasePath(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/pages/index.tsx", `import { getCollection } from "krate/content";
export default function Home() {
  const post = getCollection("blog")[0];
  return <main><article innerHTML={post.html} /></main>;
}
`)
	writeFileRel(t, root, "content/blog/hello.md", "---\ntitle: Hello\n---\nSee [flags](/flags/), [rel](flags/), [ext](https://example.com/x) and [hash](#top).\n")
	cfg := contentConfigFor(root, map[string]any{"title": "string"})
	cfg.BasePath = "/sub"
	cfg.Minify = false
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	html := string(data)
	for _, want := range []string{`href="/sub/flags/"`, `href="flags/"`, `href="https://example.com/x"`, `href="#top"`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s in:\n%s", want, html)
		}
	}
}

func TestDevSlugFindMatchesFullFold(t *testing.T) {
	collections := map[string][]content.Entry{"blog": {
		{Slug: "other", Data: map[string]any{"title": "Other"}},
		{Slug: "target", Path: "target.md", Body: "A & B", HTML: "<p>A &amp; B</p>", Data: map[string]any{
			"title": "A man's \"title\"", "draft": false, "tags": []any{"one", "two"},
		}},
	}}
	ic := inlineCtx{dev: true, collections: collections}
	bindings := map[string]string{"slug": "'target'"}
	for _, src := range []string{
		`getCollection("blog").find(p => p.slug === "target")`,
		`getCollection("blog").find(p => p.slug === slug).data.title`,
		`getCollection("blog").find((p) => p.slug === slug).html`,
	} {
		parse := func() ast.Expr { return parseInlineSource(src).Body[0].(*ast.ExprStmt).Expression }
		want := foldCollectionChain(parse(), collections, bindings)
		got := ic.foldSlugFind(parse(), bindings)
		if got == nil || !reflect.DeepEqual(got, want) {
			t.Errorf("%s: narrowed fold %#v, full fold %#v", src, got, want)
		}
	}

	const source = `const slug = "target";
const post = getCollection("blog").find(p => p.slug === slug);
const title = post.data.title;
const html = post.html;`
	full, dev := parseInlineSource(source), parseInlineSource(source)
	(&Builder{contentCollections: collections}).InlineContent(full)
	(&Builder{DevMode: true, contentCollections: collections}).InlineContent(dev)
	if !reflect.DeepEqual(full, dev) {
		t.Error("dev and production folds differ for a post accessed through an alias")
	}
}

func TestDevSlugFindFallsBack(t *testing.T) {
	ic := inlineCtx{dev: true, collections: map[string][]content.Entry{"blog": {
		{Slug: "other"}, {Slug: "target"}, {Slug: "duplicate"}, {Slug: "duplicate"},
	}}}
	bindings := map[string]string{"p": "'target'"}
	for _, expr := range []string{
		`find(p => p.slug === "missing")`,
		`find(p => p.slug === "duplicate")`,
		`find(p => p.slug === dynamic)`,
		`find(p => p.slug === p)`,
		`find(p => p.slug == "target")`,
		`find(p => p.slug === "target" || p.featured)`,
		`find(p => p.data.slug === "target")`,
		`find(p => p[slug] === "target")`,
		`find((p, i) => p.slug === "target")`,
		`find(async p => p.slug === "target")`,
		`find(p => { sideEffect(); return p.slug === "target"; })`,
		`filter(p => p.checked).find(p => p.slug === "target")`,
		`find(p => p.slug === "target").data.notPresent`,
	} {
		call := parseInlineSource(`getCollection("blog").` + expr).Body[0].(*ast.ExprStmt)
		if got := ic.foldSlugFind(call.Expression, bindings); got != nil {
			t.Errorf("unsafe fast path for %s: %#v", expr, got)
		}
	}
}
