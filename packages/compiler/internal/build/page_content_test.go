package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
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
		if got := staticCollectionReads(parseInlineSource(tc.source)); got == nil || *got != tc.want {
			t.Errorf("projection for %q: got %+v, want %+v", tc.source, got, tc.want)
		}
	}
}
