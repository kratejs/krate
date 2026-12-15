package build

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/annotator"
)

func TestPageContentInvalidation(t *testing.T) {
	root := t.TempDir()
	cfg := contentConfigFor(root, map[string]any{"title": "string"})
	cfg.Output = "static"
	const imp = `import { getCollection } from "krate/content";
`
	const tpl = imp + `export function generateStaticParams(){return getCollection("blog").map(p=>({slug:p.slug}));}
export default function Post(props) {
  const post=getCollection("blog").find(p=>p.slug===props.params?.slug);
  return <main><h1>{post.data.title}</h1><div dangerouslySetInnerHTML={{__html:post.html}}/></main>
}`
	writeFileRel(t, root, "src/pages/blog/[slug].tsx", tpl)
	writeFileRel(t, root, "src/pages/index.tsx", imp+`export default function Index(){
      const notes=getCollection("blog").filter(p=>!p.data.draft).sort((a,b)=>a.data.title<b.data.title?1:-1);
      return <main>{notes.length}{notes.map(p=><h1>{p.data.title}</h1>)}</main>
    }`)
	writeFileRel(t, root, "src/pages/summary.tsx", imp+`export default function Summary(){
      return <main>{getCollection("blog").map(p=><h2>{p.body}</h2>)}</main>
    }`)
	writeFileRel(t, root, "src/pages/about.tsx", `export default function About(){return <main>About</main>}`)
	writeFileRel(t, root, "src/pages/_layout.tsx", `export default function Layout({children}){return <article>{children}</article>}`)
	post := func(slug, title, body string) {
		writeFileRel(t, root, "content/blog/"+slug+".md", "---\ntitle: "+title+"\n---\n"+body+"\n")
	}
	build := func(step string, hits, misses int64) {
		t.Helper()
		b := New(root, cfg)
		b.diskCache.enabled = true
		if log, err := captureBuild(b); err != nil {
			t.Fatalf("%s: %v %s", step, err, log)
		}
		if h, m := b.diskCache.stats(); h != hits || m != misses {
			t.Errorf("%s: got %d hits and %d misses, want %d and %d", step, h, m, hits, misses)
		}
	}
	require := func(route, text string) {
		t.Helper()
		data, err := os.ReadFile(filepath.Join(cfg.OutDir, route, "index.html"))
		if err != nil || !strings.Contains(string(data), text) {
			t.Errorf("%q missing %q: %v", route, text, err)
		}
	}
	post("one", "First", "first body")
	post("two", "Second", "second body")
	build("initial", 0, 6)
	build("unchanged", 5, 1) // The dynamic template always runs.
	post("one", "First", "other body")
	build("body", 3, 3) // Only the template, selected page and body list run.
	require("blog/one", "other body")
	require("summary", "other body")
	post("one", "Updated", "other body")
	build("metadata", 2, 4)
	require("blog/one", "Updated")
	require("", "Updated")
	post("three", "Third", "new body")
	build("membership", 3, 4)
	require("blog/three", "new body")
	require("", "Third")
	writeFileRel(t, root, "src/pages/_layout.tsx", imp+`export default function Layout({children}){
      const featured=getCollection("blog").find(p=>p.slug==="one");
      return <article><aside>{featured.body}</aside>{children}</article>
    }`)
	build("layout", 0, 7)
	post("one", "Updated", "layout edit")
	build("layout dependency", 0, 7)
	require("blog/two", "layout edit")
	require("about", "layout edit")
}

func TestPageContentImplicitLayout(t *testing.T) {
	root := t.TempDir()
	cfg := contentConfigFor(root, map[string]any{"title": "string"})
	cfg.Output = "static"
	writeFileRel(t, root, "src/pages/index.tsx", `export default function Index(){ return <p>Page</p> }`)
	writeFileRel(t, root, "src/pages/_layout.tsx", `export default function Layout({children}){
      const featured=getCollection("blog").find(p=>p.slug==="one");
      return <div><aside>{featured.body}</aside>{children}</div>
    }`)
	for _, marker := range []string{"before", "after"} {
		writeFileRel(t, root, "content/blog/one.md", "---\ntitle: Test\n---\n"+marker+"\n")
		b := New(root, cfg)
		b.diskCache.enabled = true
		if log, err := captureBuild(b); err != nil {
			t.Fatalf("%v %s", err, log)
		}
		data, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
		if err != nil || !strings.Contains(string(data), marker) {
			t.Errorf("missing %q in layout: %v", marker, err)
		}
	}
}

func TestPageContentReadsRequireProof(t *testing.T) {
	const source = `getCollection("blog")`
	const params = `export function generateStaticParams(){return getCollection("blog").map(p=>({slug:p.slug}))}`
	index := func(render string) string {
		return `export default function Page(){const posts=getCollection("blog");return ` + render + `}`
	}
	for name, expr := range map[string]string{
		"helper":               index("posts.map(p=>inspect(p))"),
		"callback aliases":     index("posts.map((p,i,all)=>all[i].body)"),
		"destructured":         index("posts.map(({html})=>html)"),
		"default parameter":    index("posts.map((p=other)=>p.data.title)"),
		"body in computed key": index("posts.map(p=>p['body'])"),
		"all fields":           index("posts.map(p=>({...p}))"),
		"spread to component":  index("posts.map(p=><Item {...p}/>)"),
		"list escapes":         index("render(posts)"),
		"dynamic access":       index("posts.map(p=>p[key])"),
		"eval":                 index("posts.map(p=>eval('p.body'))"),
		"drill into body":      source + ".filter(p=>p.html).map(p=>p.slug)",
		"filter callback":      source + ".filter(p=>use(p)).map(p=>p.data.title)",
		"ambiguous slug":       source + `.find(p=>p.slug=="one")`,
		"alternate slug":       source + `.find(p=>p.slug==="one" || p.slug==="two")`,
		"second entry":         source + `.find(p=>p.slug==="one");` + source + `.find(p=>p.slug==="two")`,
		"second collection":    source + `.find(p=>p.slug==="one");getCollection("other").map(x=>x.slug)`,
		"ambiguous related":    source + `.find(p=>p.slug==="one");getCollection("other").find(p=>p.slug===key)`,
		"multiple related":     source + `.find(p=>p.slug==="one");getCollection("other").find(p=>p.slug==="a");getCollection("other").find(p=>p.slug==="b")`,
		"unseen reference":     source + `.find(p=>p.slug==="one"); function other(x=getCollection("other")){return x}`,
		"map also reads body":  params + source + `.map(p=>p.html)`,
	} {
		if got := staticCollectionReads(parseInlineSource(expr)); got != nil {
			t.Errorf("%s: unexpected projection %+v", name, got)
		}
	}
	for _, tc := range []struct {
		source string
		want   pageContentScope
	}{
		{params + `export default function Page(){return generateStaticParams().length}`, pageContentScope{Collection: "blog", Membership: true}},
		{params + source + `.find(p=>p.slug==="one")`, pageContentScope{Collection: "blog", Slug: "one"}},
		{source + `.map(p=>p.slug)`, pageContentScope{Collection: "blog", Membership: true}},
		{source + `.filter(p=>!p.data.draft).map(p=>p.data.title)`, pageContentScope{Collection: "blog", Metadata: true}},
		{index("posts.map(p=>p.path)"), pageContentScope{Collection: "blog", Metadata: true}},
	} {
		if got := staticCollectionReads(parseInlineSource(tc.source)); got == nil || !reflect.DeepEqual(*got, tc.want) {
			t.Errorf("projection for %q: got %+v, want %+v", tc.source, got, tc.want)
		}
	}
}

func TestPageContentCrossCollectionLookup(t *testing.T) {
	root := t.TempDir()
	cfg := contentConfigFor(root, map[string]any{"title": "string"})
	cfg.Output = "static"
	cfg.Content["stations"] = map[string]any{"dir": "content/stations", "schema": map[string]any{"title": "string"}}
	writeFileRel(t, root, "src/pages/index.tsx", `import {getCollection} from "krate/content";
 export default function Index(){
 const entry=getCollection("stations").find(p=>p.slug==="first");
 const report=getCollection("blog").find(p=>p.slug==="featured");
 return <main><section>{entry.body}</section><aside>{report.body}</aside></main>
 }`)
	post := func(path, text string) {
		writeFileRel(t, root, "content/"+path+".md", "---\ntitle: Test\n---\n"+text+"\n")
	}
	verify := func(step string, hits int64, first, second string) {
		t.Helper()
		b := New(root, cfg)
		b.diskCache.enabled = true
		if log, err := captureBuild(b); err != nil {
			t.Fatalf("%s: %s %v", step, log, err)
		}
		if h, _ := b.diskCache.stats(); h != hits {
			t.Errorf("%s: got %d hits, want %d", step, h, hits)
		}
		data, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
		if err != nil || !strings.Contains(string(data), first) || !strings.Contains(string(data), second) {
			t.Errorf("%s: missing current entries: %v", step, err)
		}
	}
	post("stations/first", "station1")
	post("blog/featured", "blog1")
	post("blog/ordinary", "other1")
	verify("initial", 0, "station1", "blog1")
	post("blog/ordinary", "other2")
	verify("unrelated", 1, "station1", "blog1")
	post("blog/featured", "blog2")
	verify("secondary", 0, "station1", "blog2")
	post("stations/first", "station2")
	verify("primary", 0, "station2", "blog2")
}

func TestCollectionSlugParams(t *testing.T) {
	root := t.TempDir()
	cfg := contentConfigFor(root, map[string]any{"title": "string"})
	writeFileRel(t, root, "src/pages/index.tsx", "export default function Home(){return <main/>}")
	for _, slug := range []string{"zeta", "alpha"} {
		writeFileRel(t, root, "content/blog/"+slug+".md", "---\ntitle: "+slug+"\n---\nbody")
	}
	b := New(root, cfg)
	if log, err := captureBuild(b); err != nil {
		t.Fatalf("%v %s", err, log)
	}
	for _, tc := range []struct {
		expr string
		fast bool
	}{
		{`getCollection("blog").map(p=>({slug:p.slug}))`, true},
		{`getCollection("blog").map(p=>({id:p.slug}))`, false},
		{`getCollection("blog").filter(p=>p.body).map(p=>({slug:p.slug}))`, false},
		{`getCollection("blog").map(p=>({slug:p.data.title}))`, false},
		{`getCollection("blog").map(p=>({slug:p.slug,other:p.body}))`, false},
	} {
		path := filepath.Join(root, "src/pages/[slug].tsx")
		writeFileRel(t, root, "src/pages/[slug].tsx", `import {getCollection} from "krate/content";
 export function generateStaticParams(){return `+tc.expr+`}
 export default function Page(){return <main/>}`)
		sl, ok := sliceModule(path, []string{"generateStaticParams"})
		if !ok {
			t.Fatalf("no slice for %s", tc.expr)
		}
		sets, fast := b.collectionSlugParams(sl, b.newBundler())
		if fast != tc.fast {
			t.Errorf("projection for %s: got %v, want %v, slice %s", tc.expr, fast, tc.fast, sl.Source)
		}
		if fast && !reflect.DeepEqual(sets, []map[string]string{{"slug": "alpha"}, {"slug": "zeta"}}) {
			t.Errorf("wrong params %v", sets)
		}
	}
}

func TestPageBindingSources(t *testing.T) {
	root := t.TempDir()
	b := New(root, contentConfigFor(root, map[string]any{"title": "string"}))
	path := b.contentModulePath()
	b.contentMods = map[string]string{"krate/content": path}
	sources := []annotator.ModuleSource{{Path: path}}
	for _, tc := range []struct {
		imports, expr string
		skip          bool
	}{
		{"getCollection", "1", true},
		{"getCollection", "getCollection('blog')", false},
		{"getCollection", "eval('getCollection')", false},
		{"getCollection as read", "read('blog')", false},
		{"getCollection, other", "other()", false},
	} {
		prog, err := parseSourceFile(filepath.Join(root, "index.tsx"), []byte("import {"+tc.imports+"} from 'krate/content'; export default function Page(){return "+tc.expr+"}"))
		if err != nil {
			t.Fatal(err)
		}
		if got := b.pageBindingSources(prog, sources); (got == nil) != tc.skip {
			t.Errorf("unexpected pruning for %s %s", tc.imports, tc.expr)
		}
		if got := b.pageBindingSources(prog, append(sources, annotator.ModuleSource{Path: "other.ts"})); len(got) != 2 {
			t.Error("discarded other module")
		}
	}
}
