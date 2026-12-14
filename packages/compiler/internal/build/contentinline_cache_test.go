package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/ast"
	"github.com/kratejs/krate/packages/compiler/internal/content"
	"github.com/kratejs/krate/packages/compiler/internal/irtree"
)

func TestCollectionFindUsesOnlyAnUnambiguousLiteralSlug(t *testing.T) {
	t.Parallel()
	entries := []content.Entry{
		{Slug: "other", Body: "unrelated", Data: map[string]any{"title": "other"}},
		{Slug: "item", Body: "expected", Data: map[string]any{"title": "Café\n''"}},
	}
	for _, tc := range []struct {
		suffix string
		narrow bool
	}{
		{`.find(p => p.slug === "item").data.title`, true},
		{`.find(p => p.slug === "item")`, true},
		{`.find(p => p.slug === "absent")`, false},
		{`.find(p => p.slug == "item")`, false},
		{`.find(p => p.slug === slug)`, false},
		{`.find((p, i) => i === 1 && p.slug === "item")`, false},
		{`.find(p => p.data.slug === "item")`, false},
		{`.find(p => p.slug === "item" || p.slug === "other")`, false},
		{`.find(async p => p.slug === "item")`, false},
		{`.slice(1).find(p => p.slug === "item")`, false},
	} {
		expr := parseInlineSource(`getCollection("blog")` + tc.suffix).Body[0].(*ast.ExprStmt).Expression
		js, _ := renderContentChain(expr, "blog", entries, nil)
		if tc.narrow {
			if strings.Contains(js, "unrelated") || !strings.Contains(js, "expected") {
				t.Errorf("did not narrow %s", tc.suffix)
			}
			got, ok := evaluateChainJSON(js)
			want, fullOK := evaluateChainJSON(content.CollectionJS(entries) + tc.suffix)
			if !ok || !fullOK || irtree.GenerateExprJS(arrayASTFromJSON(got), nil) != irtree.GenerateExprJS(arrayASTFromJSON(want), nil) {
				t.Errorf("narrowed result of %s differs from full evaluation: %v vs %v", tc.suffix, got, want)
			}
			dupe := append(entries, content.Entry{Slug: "item", Body: "duplicate"})
			js, _ = renderContentChain(expr, "blog", dupe, nil)
			if !strings.Contains(js, "duplicate") || !strings.Contains(js, "unrelated") {
				t.Errorf("narrowed duplicate slug for %s", tc.suffix)
			}
		} else if js != "" && !strings.Contains(js, "unrelated") {
			t.Errorf("incorrectly narrowed %s", tc.suffix)
		}
	}
}

func TestCollectionMapKeepsObservableFields(t *testing.T) {
	t.Parallel()
	data := map[string][]content.Entry{"blog": {{Slug: "item", Body: "sensitive", Data: map[string]any{"title": "hello"}}}}
	for _, tc := range []struct {
		fn   string
		keep bool
	}{
		{`p => ({ slug: p.slug })`, false},
		{`p => p.slug`, false},
		{`p => ({ slug: p.slug, title: p.data.title })`, true},
		{`p => ({ ...p })`, true},
		{`p => p`, true},
		{`p => ({[p.body]:p.slug})`, true},
		{`(p,i,all) => all[0].body`, true},
	} {
		expr := parseInlineSource(`getCollection("blog").map(` + tc.fn + `)`).Body[0].(*ast.ExprStmt).Expression.(*ast.CallExpr)
		receiver := foldContentMapReceiver(expr, data, nil)
		js := irtree.GenerateExprJS(receiver, nil)
		if !strings.Contains(js, "item") || strings.Contains(js, "sensitive") != tc.keep {
			t.Errorf("unexpected projection for %s: %s", tc.fn, js)
		}
	}
}

func TestCollectionReplayReflectsBodyMetadataAndAddedRoutes(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := contentConfigFor(root, map[string]any{"title": "string"})
	cfg.Output = "static"
	const tpl = `import { getCollection } from "krate/content";
export function generateStaticParams() { return getCollection("blog").map(p => ({slug:p.slug})); }
export default function Post(props) {
  const post=getCollection("blog").find(p => p.slug === props.params?.slug);
  return <main><h1>{post.data.title}</h1><div dangerouslySetInnerHTML={{__html:post.html}}/></main>;
}`
	writeFileRel(t, root, "src/pages/blog/[slug].tsx", tpl)
	writeFileRel(t, root, "src/pages/index.tsx", `import { getCollection } from "krate/content";
export default function Home() { return <main>{getCollection("blog").map(p => <h2>{p.data.title}</h2>)}</main>; }`)
	post := func(name, title, body string) {
		writeFileRel(t, root, "content/blog/"+name+".md", "---\ntitle: "+title+"\n---\n"+body+"\n")
	}
	build := func(useCache bool) *Builder {
		t.Helper()
		b := New(root, cfg)
		b.diskCache.enabled = useCache
		if logs, err := captureBuild(b); err != nil {
			t.Fatalf("%v: %s", err, logs)
		}
		return b
	}
	read := func(name string) string {
		t.Helper()
		data, err := os.ReadFile(filepath.Join(cfg.OutDir, name, "index.html"))
		if err != nil {
			t.Fatal(err)
		}
		return string(data)
	}
	post("one", "First", "first body")
	post("two", "Second", "second body")
	build(true)
	if hits, _ := build(true).diskCache.stats(); hits < 3 {
		t.Fatalf("expected all three page bodies to replay, got %d", hits)
	}
	post("one", "Revised", "changed body")
	post("three", "Third", "third body")
	build(true)
	if !strings.Contains(read("blog/one"), "changed body") || !strings.Contains(read("blog/one"), "Revised") || !strings.Contains(read(""), "Third") || !strings.Contains(read("blog/three"), "third body") {
		t.Fatal("content or metadata change not reflected")
	}
	build(true)
	before := map[string]string{}
	for _, p := range []string{"", "blog/one", "blog/two", "blog/three"} {
		before[p] = read(p)
	}
	build(false)
	for p, have := range before {
		if want := read(p); have != want {
			t.Errorf("replay %q differs from uncached output", p)
		}
	}
}
