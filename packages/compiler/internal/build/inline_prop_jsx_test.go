package build

import (
	"strings"
	"testing"
)

// JSX, components and functions written inline in a prop render at build
// time, as the same values in a module constant do.
func TestInlinePropValuesRenderAtBuildTime(t *testing.T) {
	t.Parallel()
	html, js := buildPageJS(t, map[string]string{
		"src/pages/index.tsx": `import { createSignal } from '@krate/runtime';
function FileIcon() { return <svg viewBox="0 0 24 24"><path d="M5 5h14v14H5z" /></svg>; }
type Item = { label: string; icon?: any; glyph?: any };
function Finder(props: { groups: { heading: string; items: Item[] }[] }) {
  const [q, setQ] = createSignal('');
  return <div class="pal"><input value={q()} onInput={(e: any) => setQ(e.target.value)} />
    {props.groups.map((g) => <section><h3>{g.heading}</h3><ul>{g.items.map((it) => <li>{it.icon}<span>{it.label}</span></li>)}</ul></section>)}</div>;
}
function Glyphs(props: { items: Item[] }) {
  return <ul class="glyphs">{props.items.map((it) => { const Glyph = it.glyph; return <li><Glyph />{it.label}</li>; })}</ul>;
}
function Pager(props: { pages: number[]; href: (p: number) => string }) {
  return <nav>{props.pages.map((p) => <a href={props.href(p)}>{p}</a>)}</nav>;
}
export default function P() {
  return <main>
    <Finder groups={[{ heading: "Files", items: [{ label: "Open", icon: <FileIcon /> }, { label: "Bold", icon: <b>B</b> }] }]} />
    <Glyphs items={[{ label: "Doc", glyph: FileIcon }]} />
    <Pager pages={[1, 2]} href={(page) => "/blog/page/" + page} />
  </main>;
}`,
	})
	flat := strings.ReplaceAll(html, `"`, "")
	for _, want := range []string{
		`<h3>Files</h3><ul><li><svg viewBox=0 0 24 24><path d=M5 5h14v14H5z></path></svg><span>Open</span></li><li><b>B</b><span>Bold</span></li></ul>`,
		`<ul class=glyphs><li><svg viewBox=0 0 24 24><path d=M5 5h14v14H5z></path></svg>Doc</li></ul>`,
		`<a href=/blog/page/1>1</a><a href=/blog/page/2>2</a>`,
	} {
		if !strings.Contains(flat, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
	if strings.Contains(js, "kbindList") || strings.Contains(js, "href") {
		t.Errorf("rows and links known at build time need no client code:\n%s", js)
	}
}
