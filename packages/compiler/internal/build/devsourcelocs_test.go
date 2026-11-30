package build

import (
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// devSrcProject has a layout, a page with nested components, a list, a
// conditional, a client component, an external island and a markdown page.
var devSrcProject = map[string]string{
	"src/pages/_layout.tsx": `export default function Layout({ children }: any) {
  return <main class="shell">{children}</main>;
}
`,
	"src/pages/index.tsx": `import { Card } from "../components/Card";
import { Outer } from "../components/Outer";
import { Pair } from "../components/Pair";
import Counter from "../components/Counter";
import { Badge } from "fake-lib";
export default function Home() {
  const items = ["a", "b"];
  const show = true;
  return (
    <section class="home">
      <Card title="Hi" />
      <Outer />
      <Pair />
      <ul>{items.map((x) => <li>{x}</li>)}</ul>
      {show ? <p class="yes">yes</p> : <p class="no">no</p>}
      <Counter start={1} />
      <Link href="/about">About</Link>
      <Badge label="b" />
    </section>
  );
}
`,
	"src/components/Card.tsx": `export function Card({ title }: any) {
  return <article class="card"><h2>{title}</h2></article>;
}
`,
	"src/components/Outer.tsx": `import { Inner } from "./Inner";
export function Outer() {
  return <Inner />;
}
`,
	"src/components/Inner.tsx": `export function Inner() {
  return <p class="inner">inner</p>;
}
`,
	"src/components/Pair.tsx": `export function Pair() {
  return (
    <>
      <dt>term</dt>
      <dd>def</dd>
    </>
  );
}
`,
	"src/components/Row.tsx": `export function Row({ label }: any) {
  return <span class="row">{label}</span>;
}
`,
	"src/components/Counter.tsx": `import { createSignal } from "@krate/runtime";
import { Row } from "./Row";
export default function Counter({ start }: any) {
  const [n, setN] = createSignal(start);
  const [open, setOpen] = createSignal(false);
  const [items, setItems] = createSignal(["x"]);
  return (
    <div class="counter">
      <button id="inc" onClick={() => setN(n() + 1)}>Count {n()}</button>
      {open() ? <em class="open">open</em> : <b class="closed">closed</b>}
      <ol>{items().map((i) => <li class="item">{i}</li>)}</ol>
      <div class="rows">{items().map((i) => <Row label={i} />)}</div>
      <button id="toggle" onClick={() => { setOpen(!open()); setItems([...items(), "y"]); }}>toggle</button>
    </div>
  );
}
`,
	"src/pages/about.md": `---
title: About
---
# About

Some *text* here.

- one
- two
`,
	"node_modules/fake-lib/package.json": `{"name":"fake-lib","version":"1.0.0","main":"index.js"}`,
	"node_modules/fake-lib/index.js": `import { jsx } from 'react/jsx-runtime';
export function Badge({ label }) { return jsx('span', { className: 'badge', children: jsx('b', { children: label }) }); }
`,
}

// srcLoc is the data-krate-src location of the first `<`+tag+rest in the
// project file rel.
func srcLoc(t *testing.T, files map[string]string, rel, needle string) string {
	t.Helper()
	src, ok := files[rel]
	if !ok {
		t.Fatalf("no file %s", rel)
	}
	i := strings.Index(src, needle)
	if i < 0 {
		t.Fatalf("%s: no %q", rel, needle)
	}
	line := strings.Count(src[:i], "\n") + 1
	col := i - strings.LastIndex(src[:i], "\n")
	return rel + ":" + strconv.Itoa(line) + ":" + strconv.Itoa(col)
}

func buildDevSrcProject(t *testing.T, dev, srcLocs bool) (string, *config.Config) {
	t.Helper()
	root := t.TempDir()
	writeProject(t, root, devSrcProject)
	linkRuntimeDist(t, root)
	withPreact(t, root)
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	b := New(root, cfg)
	b.DevMode = dev
	b.SourceLocations = srcLocs
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	return root, cfg
}

var devStartTagRe = regexp.MustCompile(`<([a-zA-Z][a-zA-Z0-9-]*)((?:\s+[^\s=>]+(?:=(?:"[^"]*"|'[^']*'|[^\s>]+))?)*)\s*/?>`)
var devAttrRe = regexp.MustCompile(`([^\s=>]+)(?:=("[^"]*"|'[^']*'|[^\s>]+))?`)

// devTags lists the start tags of html as maps of their attributes, with
// the tag name under "<".
func devTags(html string) []map[string]string {
	html = regexp.MustCompile(`(?s)<script\b.*?</script>`).ReplaceAllString(html, "")
	var out []map[string]string
	for _, m := range devStartTagRe.FindAllStringSubmatch(html, -1) {
		attrs := map[string]string{"<": m[1]}
		for _, a := range devAttrRe.FindAllStringSubmatch(m[2], -1) {
			v := strings.Trim(a[2], `"'`)
			attrs[a[1]] = strings.ReplaceAll(v, "&amp;", "&")
		}
		out = append(out, attrs)
	}
	return out
}

// devTag returns the first tag whose attributes include all of want.
func devTag(t *testing.T, tags []map[string]string, want map[string]string) map[string]string {
	t.Helper()
	for _, tag := range tags {
		ok := true
		for k, v := range want {
			if tag[k] != v {
				ok = false
				break
			}
		}
		if ok {
			return tag
		}
	}
	t.Fatalf("no tag with %v in %v", want, tags)
	return nil
}

func TestDevSourceLocationsSSR(t *testing.T) {
	t.Parallel()
	_, cfg := buildDevSrcProject(t, true, true)
	f := devSrcProject
	html, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	tags := devTags(string(html))
	page := "src/pages/index.tsx"
	for _, c := range []struct {
		want                 map[string]string
		src, comp, dyn, desc string
	}{
		{map[string]string{"<": "main", "class": "shell"}, srcLoc(t, f, "src/pages/_layout.tsx", "<main"), "", "", "layout root"},
		{map[string]string{"<": "section"}, srcLoc(t, f, page, "<section"), "", "", "page root"},
		{map[string]string{"<": "article"}, srcLoc(t, f, "src/components/Card.tsx", "<article"), "Card@" + srcLoc(t, f, page, "<Card"), "", "component root"},
		{map[string]string{"<": "h2"}, srcLoc(t, f, "src/components/Card.tsx", "<h2"), "", "", "component child"},
		{map[string]string{"<": "p", "class": "inner"}, srcLoc(t, f, "src/components/Inner.tsx", "<p"), "Outer@" + srcLoc(t, f, page, "<Outer") + ";Inner@" + srcLoc(t, f, "src/components/Outer.tsx", "<Inner"), "", "component chain"},
		{map[string]string{"<": "dt"}, srcLoc(t, f, "src/components/Pair.tsx", "<dt"), "Pair@" + srcLoc(t, f, page, "<Pair"), "", "first fragment root"},
		{map[string]string{"<": "dd"}, srcLoc(t, f, "src/components/Pair.tsx", "<dd"), "Pair@" + srcLoc(t, f, page, "<Pair"), "", "second fragment root"},
		{map[string]string{"<": "li"}, srcLoc(t, f, page, "<li"), "", "map", "list item"},
		{map[string]string{"<": "p", "class": "yes"}, srcLoc(t, f, page, `<p class="yes"`), "", "cond", "conditional branch"},
		{map[string]string{"<": "div", "class": "counter"}, srcLoc(t, f, "src/components/Counter.tsx", "<div"), "Counter@" + srcLoc(t, f, page, "<Counter"), "", "client component root"},
		{map[string]string{"<": "b", "class": "closed"}, srcLoc(t, f, "src/components/Counter.tsx", "<b "), "", "cond", "client conditional"},
		{map[string]string{"<": "li", "class": "item"}, srcLoc(t, f, "src/components/Counter.tsx", `<li class="item"`), "", "map", "client list item"},
		{map[string]string{"<": "span", "class": "row"}, srcLoc(t, f, "src/components/Row.tsx", "<span"), "Row@" + srcLoc(t, f, "src/components/Counter.tsx", "<Row"), "", "component in a client list"},
		{map[string]string{"<": "a", "href": "/about"}, srcLoc(t, f, page, "<Link"), "", "", "built-in Link"},
	} {
		tag := devTag(t, tags, c.want)
		if tag["data-krate-src"] != c.src || tag["data-krate-comp"] != c.comp || tag["data-krate-dyn"] != c.dyn {
			t.Errorf("%s: src=%q comp=%q dyn=%q, want src=%q comp=%q dyn=%q", c.desc, tag["data-krate-src"], tag["data-krate-comp"], tag["data-krate-dyn"], c.src, c.comp, c.dyn)
		}
	}
	// A conditional's other branch is a template the runtime clones.
	if !strings.Contains(string(html), srcLoc(t, f, "src/components/Counter.tsx", "<em")) {
		t.Errorf("the hoisted template of <em> has no source location:\n%s", html)
	}
	// An island from node_modules names its call site; its own elements
	// have no source location.
	badge := devTag(t, tags, map[string]string{"<": "span", "class": "badge"})
	if badge["data-krate-comp"] != "Badge@"+srcLoc(t, f, page, "<Badge") || badge["data-krate-src"] != "" {
		t.Errorf("island root: %v", badge)
	}
	if b := devTag(t, tags, map[string]string{"<": "b", "class": ""}); b["data-krate-src"] != "" && strings.Contains(b["data-krate-src"], "node_modules") {
		t.Errorf("island inner element marked: %v", b)
	}
	for _, tag := range tags {
		if strings.Contains(tag["data-krate-src"], "node_modules") || strings.HasPrefix(tag["data-krate-src"], "/") {
			t.Errorf("location outside the project source: %v", tag)
		}
	}

	// Markdown blocks carry the .md path and line (frontmatter counted).
	about, err := os.ReadFile(filepath.Join(cfg.OutDir, "about", "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	md := devTags(string(about))
	for _, c := range []struct {
		tag, text string
		line      int
	}{{"h1", "", 4}, {"p", "", 6}, {"ul", "", 8}} {
		got := devTag(t, md, map[string]string{"<": c.tag})["data-krate-src"]
		if want := "src/pages/about.md:" + strconv.Itoa(c.line) + ":1"; got != want {
			t.Errorf("markdown <%s>: %q, want %q", c.tag, got, want)
		}
	}

	// The client code creates list rows and components with their locations.
	js, _ := filepath.Glob(filepath.Join(cfg.OutDir, "index.*.js"))
	var code strings.Builder
	for _, p := range js {
		b, _ := os.ReadFile(p)
		code.Write(b)
	}
	if !strings.Contains(code.String(), srcLoc(t, f, "src/components/Counter.tsx", `<li class="item"`)) {
		t.Errorf("hydration code renders list rows without their location")
	}
	if !strings.Contains(code.String(), "Row@"+srcLoc(t, f, "src/components/Counter.tsx", "<Row")) {
		t.Errorf("hydration code renders components without their call site")
	}
}

// TestDevSourceLocationsOff checks that nothing is emitted unless a dev build
// asked for it: never in production output, never in a plain dev build.
func TestDevSourceLocationsOff(t *testing.T) {
	t.Parallel()
	for _, c := range []struct {
		name         string
		dev, srcLocs bool
	}{{"production", false, true}, {"dev without the option", true, false}} {
		t.Run(c.name, func(t *testing.T) {
			t.Parallel()
			_, cfg := buildDevSrcProject(t, c.dev, c.srcLocs)
			err := filepath.WalkDir(cfg.OutDir, func(p string, d fs.DirEntry, err error) error {
				if err != nil || d.IsDir() {
					return err
				}
				switch filepath.Ext(p) {
				case ".html", ".js", ".mjs", ".json":
				default:
					return nil
				}
				data, err := os.ReadFile(p)
				if err != nil {
					return err
				}
				for _, a := range []string{"data-krate-src", "data-krate-comp", "data-krate-dyn"} {
					if strings.Contains(string(data), a) {
						t.Errorf("%s contains %s", p, a)
					}
				}
				return nil
			})
			if err != nil {
				t.Fatal(err)
			}
		})
	}
}

// TestDevSourceLocationsClientDOM runs the dev build in a DOM: elements the
// runtime creates (a conditional branch, list rows, components in a list)
// carry their locations too, and hydration reports nothing.
func TestDevSourceLocationsClientDOM(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/pages/index.tsx":        "import Counter from \"../components/Counter\";\nexport default function Home() {\n  return <section><Counter start={1} /></section>;\n}\n",
		"src/components/Counter.tsx": devSrcProject["src/components/Counter.tsx"],
		"src/components/Row.tsx":     devSrcProject["src/components/Row.tsx"],
	}
	counter := "src/components/Counter.tsx"
	em := srcLoc(t, files, counter, "<em")
	li := srcLoc(t, files, counter, `<li class="item"`)
	row := "Row@" + srcLoc(t, files, counter, "<Row")
	span := srcLoc(t, files, "src/components/Row.tsx", "<span")
	check := `
const doc = win.document;
const counter = doc.querySelector('.counter');
if (!counter || counter.getAttribute('data-krate-comp') !== 'Counter@src/pages/index.tsx:3:19') fail('counter root: ' + (counter && counter.outerHTML));
doc.querySelector('#toggle').click();
await new Promise((r) => setTimeout(r, 50));
const em = doc.querySelector('em.open');
if (!em) fail('the conditional did not switch: ' + counter.outerHTML);
if (em.getAttribute('data-krate-src') !== '` + em + `' || em.getAttribute('data-krate-dyn') !== 'cond') fail('em: ' + em.outerHTML);
const items = doc.querySelectorAll('li.item');
if (items.length !== 2) fail('list rows: ' + counter.outerHTML);
for (const li of items) {
  if (li.getAttribute('data-krate-src') !== '` + li + `' || li.getAttribute('data-krate-dyn') !== 'map') fail('row: ' + li.outerHTML);
}
const rows = doc.querySelectorAll('span.row');
if (rows.length !== 2) fail('component rows: ' + counter.outerHTML);
for (const r of rows) {
  if (r.getAttribute('data-krate-src') !== '` + span + `' || r.getAttribute('data-krate-comp') !== '` + row + `') fail('component row: ' + r.outerHTML);
}
const noisy = warnings.concat(consoleErrors).filter((m) => !/\[krate\] dev/.test(m));
if (noisy.length) fail('console: ' + noisy.join('\n'));
`
	runHeadlessProject(t, files, check, func(b *Builder) {
		b.DevMode = true
		b.SourceLocations = true
	})
}
