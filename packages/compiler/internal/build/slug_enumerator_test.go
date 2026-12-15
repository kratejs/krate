package build

import "testing"

func TestPruneSlugEnumerator(t *testing.T) {
	const head = "import {getCollection} from 'krate/content'; export function generateStaticParams(){return "
	const slugs = "getCollection('blog').map(p=>({slug:p.slug}))"
	for _, tc := range []struct {
		desc, enumeration, render string
		prune                     bool
	}{
		{"build only", slugs, "getCollection('blog').find(p=>p.slug==='one')", true},
		{"called by page", slugs, "generateStaticParams().length", false},
		{"passed by reference", slugs, "use(generateStaticParams)", false},
		{"dynamic access", slugs, "eval(name)", false},
		{"computed reference", slugs, "globalThis['generateStaticParams']()", false},
		{"shadowing", slugs, "((generateStaticParams)=>generateStaticParams())(fn)", false},
		{"recursive generator", "generateStaticParams()", "1", false},
		{"other property", "getCollection('blog').map(p=>({id:p.slug}))", "1", false},
		{"different collection", "getCollection('news').map(p=>({slug:p.slug}))", "1", false},
		{"arbitrary callback", "getCollection('blog').map(p=>use(p))", "1", false},
	} {
		t.Run(tc.desc, func(t *testing.T) {
			src := head + tc.enumeration + ";} export default function Page(){return " + tc.render + "}"
			prog, err := parseSourceFile("index.tsx", []byte(src))
			if err != nil {
				t.Fatal(err)
			}
			if !hasGenerateStaticParams(prog) {
				t.Fatal("missing generator before pruning")
			}
			page := prog.Body[len(prog.Body)-1]
			pruneSlugEnumerator(prog, src, "blog")
			if hasGenerateStaticParams(prog) == tc.prune || prog.Body[len(prog.Body)-1] != page {
				t.Fatal("unexpected generator or page after pruning")
			}
		})
	}
}
