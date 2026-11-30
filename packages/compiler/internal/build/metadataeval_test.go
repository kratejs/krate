package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func readMetaDist(t *testing.T, root, rel string) string {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(root, "dist", filepath.FromSlash(rel)))
	if err != nil {
		t.Fatal(err)
	}
	return string(data)
}

func headOf(html string) string {
	if i := strings.Index(html, "</head>"); i >= 0 {
		return strings.ReplaceAll(html[:i], `"`, "")
	}
	return html
}

// generateMetadata runs at build time for a static page: once per
// generateStaticParams entry, merged under the layout's metadata, with the tags
// in the page's own <head>.
func TestGenerateMetadataBakesTagsPerStaticParam(t *testing.T) {
	t.Parallel()
	b, root := hooksProject(t, map[string]string{
		"src/pages/index.tsx": `export default function Home() { return <p>home</p>; }`,
		"src/pages/_layout.tsx": `export const metadata = { title: { default: "Site", template: "%s | Site" }, description: "layout", metadataBase: "https://x.example" };
export default function L({ children }: any) { return <div>{children}</div>; }`,
		"src/pages/blog/[slug].tsx": `export function generateStaticParams() { return [{ slug: "a" }, { slug: "b" }]; }
export async function generateMetadata({ params }: any, parent: Promise<any>) {
  const { slug } = await params;
  const above = await parent;
  return { title: "Post " + slug, openGraph: { title: "OG " + slug, images: ["/og/" + slug + ".png"], description: above.description } };
}
export default function Post({ params }: any) { return <h1>{params.slug}</h1>; }`,
	})
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	for _, slug := range []string{"a", "b"} {
		head := headOf(readMetaDist(t, root, "blog/"+slug+"/index.html"))
		for _, want := range []string{
			"<title>Post " + slug + " | Site</title>",
			"<meta name=description content=layout>",
			"<meta property=og:title content=\"OG " + slug + "\">",
			"https://x.example/og/" + slug + ".png",
		} {
			if !strings.Contains(strings.ReplaceAll(head, `"`, ""), strings.ReplaceAll(want, `"`, "")) {
				t.Errorf("/blog/%s head lacks %q:\n%s", slug, want, head)
			}
		}
		if strings.Contains(head, "Post "+map[string]string{"a": "b", "b": "a"}[slug]) {
			t.Errorf("/blog/%s carries the other entry's title:\n%s", slug, head)
		}
	}
	// The layout's own metadata reaches pages that export none.
	home := headOf(readMetaDist(t, root, "index.html"))
	if !strings.Contains(home, "<title>Site</title>") || !strings.Contains(home, "content=layout") {
		t.Errorf("the layout's metadata must reach the home page:\n%s", home)
	}
}

// A page whose metadata is a call and that holds module-level JSX (local or
// imported) still gets its tags, and the JSX still renders.
func TestCallMetadataWithModuleLevelJSX(t *testing.T) {
	t.Parallel()
	b, root := hooksProject(t, map[string]string{
		"src/lib/seo.ts":          `export function pageMetadata(title: string, description: string) { return { title, description, openGraph: { title } }; }`,
		"src/components/hero.tsx": `export const hero = <h1>Imported Hero</h1>;`,
		"src/pages/about.tsx": `import { pageMetadata } from '../lib/seo';
export const metadata = pageMetadata('About', 'About us');
const hero = <h1>Local Hero</h1>;
export default function About() { return <main>{hero}<p>Text</p></main>; }`,
		"src/pages/team.tsx": `import { pageMetadata } from '../lib/seo';
import { hero } from '../components/hero.tsx';
export const metadata = pageMetadata('Team', 'Team page');
export default function Team() { return <main>{hero}<p>Text</p></main>; }`,
	})
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	for route, want := range map[string][2]string{
		"about/index.html": {"About", "Local Hero"},
		"team/index.html":  {"Team", "Imported Hero"},
	} {
		html := readMetaDist(t, root, route)
		head := headOf(html)
		for _, w := range []string{"<title>" + want[0] + "</title>", "name=description content=", "og:title content=" + want[0]} {
			if !strings.Contains(head, w) {
				t.Errorf("%s head lacks %q:\n%s", route, w, head)
			}
		}
		if !strings.Contains(html, "<h1>"+want[1]+"</h1>") {
			t.Errorf("%s lacks the hero JSX:\n%s", route, html)
		}
	}
}

func TestMetadataExportPositionNamesTheExport(t *testing.T) {
	t.Parallel()
	name, line, col, text := metadataExportPosition("import x from 'y';\n\nexport const metadata = f();\n")
	if name != "metadata" || line != 3 || col != 1 || text != "export const metadata = f();" {
		t.Errorf("got %q %d:%d %q", name, line, col, text)
	}
}

// The metadata call runs without the rest of the page module: browser code at
// module scope in an imported component, a module that reads __dirname, and JSX that uses the Link global all stay out of it.
func TestCallMetadataEvaluatesOnlyItsOwnClosure(t *testing.T) {
	t.Parallel()
	b, root := hooksProject(t, map[string]string{
		"src/lib/seo.ts":           `export function pageMetadata(title: string, description: string) { return { title, description, openGraph: { title, images: ['/og.png'] } }; }`,
		"src/components/chart.tsx": "const el = document.querySelector('#chart');\nexport function Chart() { return <i>{String(el)}</i>; }",
		"src/lib/dirs.ts":          "export const here = __dirname;\nexport const ready = true;",
		"src/pages/about.tsx": `import { pageMetadata } from '../lib/seo';
import { Chart } from '../components/chart';
import { here } from '../lib/dirs';
export const metadata = pageMetadata('About', 'About us');
const nav = <Link href="/">Home</Link>;
export default function About() { return <main>{nav}<Chart />{here}</main>; }`,
		"src/pages/404.tsx": `import { pageMetadata } from '../lib/seo';
export const metadata = pageMetadata('Missing', 'Not here');
export default function NotFound() { return <h1>Missing</h1>; }`,
	})
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	head := headOf(readMetaDist(t, root, "about/index.html"))
	for _, w := range []string{"<title>About</title>", "name=description content=", "og:title content=About", "og:image"} {
		if !strings.Contains(head, w) {
			t.Errorf("about head lacks %q:\n%s", w, head)
		}
	}
	if out := logs(); strings.Contains(out, "KR7122") {
		t.Errorf("metadata evaluation warned:\n%s", out)
	}
}

// A failing metadata export is reported at its own line, also on a special
// page, and a segment that fails is reported at that segment's export.
func TestMetadataWarningCarriesThePosition(t *testing.T) {
	t.Parallel()
	b, _ := hooksProject(t, map[string]string{
		"src/lib/seo.ts":      `export function pageMetadata(): never { throw new Error("no title"); }`,
		"src/pages/index.tsx": `export default function Home() { return <p>home</p>; }`,
		"src/pages/404.tsx": `import { pageMetadata } from '../lib/seo';

export const metadata = pageMetadata();
export default function NotFound() { return <h1>Missing</h1>; }`,
		"src/pages/docs/_layout.tsx": `export async function generateMetadata() { throw new Error("layout boom"); }
export default function L({ children }: any) { return <div>{children}</div>; }`,
		"src/pages/docs/intro.tsx": `export default function Intro() { return <p>intro</p>; }`,
	})
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	out := logs()
	for _, want := range []string{"src/pages/404.tsx:3:1", "src/pages/docs/_layout.tsx:1:1"} {
		if !strings.Contains(out, want) {
			t.Errorf("warnings lack %q:\n%s", want, out)
		}
	}
	if strings.Contains(out, ":0:0") {
		t.Errorf("a warning has no position:\n%s", out)
	}
}

// generateStaticParams runs without the page's component tree: a lazy()
// loader in an imported component does not matter to it, and the page still
// builds and renders.
func TestGenerateStaticParamsPageWithLazyBuilder(t *testing.T) {
	t.Parallel()
	b, root := hooksProject(t, map[string]string{
		"src/components/builder.tsx": `import { lazy, Suspense, useState } from 'react';
const Wizard = lazy(() => import('./setup-wizard').then((m) => m.SetupWizard));
export function Builder() {
  const [open, setOpen] = useState(false);
  return <div><button onClick={() => setOpen(true)}>open</button>{open ? <Suspense fallback={<p>loading</p>}><Wizard /></Suspense> : null}</div>;
}`,
		"src/components/setup-wizard.tsx": `export function SetupWizard() { return <p>wizard</p>; }`,
		"src/pages/site/[id].tsx": `import { Builder } from '../../components/builder';
export function generateStaticParams() { return [{ id: 'one' }]; }
export default function Site() { return <main><h1>Site page</h1><Builder /></main>; }`,
	})
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	html := readMetaDist(t, root, "site/one/index.html")
	if !strings.Contains(html, "Site page") {
		t.Errorf("the generated page is missing its content:\n%s", html)
	}
}

// A layout's metadata is evaluated at build time with React bundled as the
// compat module; a client module in the layout's imports that calls useId must
// still bundle (the compat module lacked a useId export, KR7122).
func TestLayoutMetadataEvaluatesWithUseIdInImports(t *testing.T) {
	t.Parallel()
	b, root := hooksProject(t, map[string]string{
		"src/components/bits.tsx": `"use client";
import { useId } from "react";
export const BOARD_TITLE = "CAD board";
function useUid() { return useId(); }
export function Field({ label }: { label: string }) {
  const id = useUid();
  return <label htmlFor={id}>{label}<input id={id} /></label>;
}`,
		"src/pages/cad/_layout.tsx": `import { Field, BOARD_TITLE } from "../../components/bits";
export const metadata = { title: BOARD_TITLE, robots: { index: false } };
export default function L({ children }: any) { return <div><Field label="Name" />{children}</div>; }`,
		"src/pages/cad/index.tsx": `export default function Board() { return <p>board</p>; }`,
	})
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	if out := logs(); strings.Contains(out, "KR7122") || strings.Contains(out, "No matching export") {
		t.Errorf("metadata evaluation failed:\n%s", out)
	}
	if head := headOf(readMetaDist(t, root, "cad/index.html")); !strings.Contains(head, "<title>CAD board</title>") || !strings.Contains(head, "noindex") {
		t.Errorf("the layout's metadata is missing:\n%s", head)
	}
}

// An openGraph or twitter object without a title or description takes the
// page's resolved ones, the way Next.js fills them.
func TestOpenGraphInheritsResolvedTitle(t *testing.T) {
	t.Parallel()
	b, root := hooksProject(t, map[string]string{
		"src/pages/_layout.tsx": `export const metadata = { title: { default: "Site", template: "%s | Site" }, openGraph: { siteName: "Site" }, twitter: { card: "summary" } };
export default function L({ children }: any) { return <div>{children}</div>; }`,
		"src/pages/index.tsx": `export const metadata = { title: "Home page", description: "About home" };
export default function Home() { return <p>home</p>; }`,
	})
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	head := headOf(readMetaDist(t, root, "index.html"))
	for _, w := range []string{
		"<title>Home page | Site</title>",
		"og:title content=Home page | Site",
		"og:site_name",
		"twitter:title content=Home page | Site",
	} {
		if !strings.Contains(head, w) {
			t.Errorf("head lacks %q:\n%s", w, head)
		}
	}
	// A description is not copied: a <Head> override would leave it stale.
	if strings.Contains(head, "og:description") || strings.Contains(head, "twitter:description") {
		t.Errorf("og/twitter description copied from the page description:\n%s", head)
	}
}

// generateStaticParams evaluates the page module at build time: JSX in a
// module-level const, or in an imported data module, compiles without React
// in scope.
func TestGenerateStaticParamsModuleLevelJSX(t *testing.T) {
	t.Parallel()
	for name, tsconfig := range map[string]string{
		"no tsconfig":  "",
		"jsx preserve": `{ "compilerOptions": { "jsx": "preserve" } }`,
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			files := map[string]string{
				"src/data/rows.tsx": `export const rows = [{ slug: 'one', icon: <b>1</b> }, { slug: 'two', icon: <b>2</b> }];`,
				"src/pages/item/[slug].tsx": `import { rows } from '../../data/rows';
const badge = <i>badge</i>;
export function generateStaticParams() { return rows.map((r) => ({ slug: r.slug })); }
export default function Item() { return <main><h1>Item page</h1>{badge}</main>; }`,
			}
			if tsconfig != "" {
				files["tsconfig.json"] = tsconfig
			}
			b, root := hooksProject(t, files)
			if err := b.BuildAll(); err != nil {
				t.Fatal(err)
			}
			for _, slug := range []string{"one", "two"} {
				html := readMetaDist(t, root, "item/"+slug+"/index.html")
				if !strings.Contains(html, "Item page") {
					t.Errorf("item/%s page missing its content:\n%s", slug, html)
				}
			}
		})
	}
}

// A page's literal metadata resolves like a layout's: icons keep their URL,
// og:image resolves against metadataBase (inherited from a layout too), the
// apple-touch-icon is kept, and a partial viewport merges onto the defaults.
func TestPageAndLayoutMetadataResolveAlike(t *testing.T) {
	t.Parallel()
	const md = `metadataBase: new URL("https://x.example"), icons: { icon: "/favicon.ico", apple: "/apple.png" }, openGraph: { images: "/og.jpg" }`
	b, root := hooksProject(t, map[string]string{
		"src/pages/index.tsx": `export const metadata = { title: "Home", ` + md + ` };
export const viewport = { maximumScale: 1 };
export default function Home() { return <p>home</p>; }`,
		"src/pages/docs/_layout.tsx": `export const metadata = { title: "Docs", ` + md + ` };
export default function L({ children }: any) { return <div>{children}</div>; }`,
		"src/pages/docs/index.tsx": `export default function Docs() { return <p>docs</p>; }`,
		"src/pages/docs/guide.tsx": `export const metadata = { title: "Guide", openGraph: { images: "/guide.jpg" } };
export default function Guide() { return <p>guide</p>; }`,
	})
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	want := []string{
		"<link rel=icon href=/favicon.ico>",
		"<link rel=apple-touch-icon href=/apple.png>",
		"<meta property=og:image content=https://x.example/og.jpg>",
	}
	for _, rel := range []string{"index.html", "docs/index.html"} {
		head := headOf(readMetaDist(t, root, rel))
		for _, w := range want {
			if !strings.Contains(head, w) {
				t.Errorf("%s head lacks %q:\n%s", rel, w, head)
			}
		}
	}
	home := headOf(readMetaDist(t, root, "index.html"))
	if !strings.Contains(home, "<meta name=viewport content=width=device-width, initial-scale=1, maximum-scale=1>") || strings.Count(home, "name=viewport") != 1 {
		t.Errorf("partial viewport must merge onto the defaults:\n%s", home)
	}
	guide := headOf(readMetaDist(t, root, "docs/guide/index.html"))
	if !strings.Contains(guide, "og:image content=https://x.example/guide.jpg") || !strings.Contains(guide, "rel=apple-touch-icon") {
		t.Errorf("page metadata must merge over the layout's, with its metadataBase:\n%s", guide)
	}
}

// Metadata evaluation never bundles what a "use server" module imports: a page
// without metadata is not loaded at all, and a page whose module must run whole
// gets its actions stubbed when their imports cannot be bundled (a native
// addon loader that requires optional packages).
func TestMetadataSkipsServerActionDependencies(t *testing.T) {
	t.Parallel()
	b, root := hooksProject(t, map[string]string{
		"node_modules/widget-native/package.json": `{"name":"widget-native","main":"index.js"}`,
		"node_modules/widget-native/index.js":     `if (process.env.WIDGET_S3) require("mock-optional-dep"); module.exports = { hash: (s) => s };`,
		"src/lib/actions.ts": `'use server';
import native from 'widget-native';
export async function save(fd: FormData) { native.hash(String(fd.get('x'))); }`,
		"src/pages/_layout.tsx": `export const metadata = { title: "Shell" };
export default function L({ children }: any) { return <div>{children}</div>; }`,
		"src/pages/index.tsx": `import { save } from '../lib/actions';
export default function Home() { return <form action={save}><button>go</button></form>; }`,
		"src/pages/about.tsx": `import { save } from '../lib/actions';
let visits = 0;
visits++;
export const metadata = { title: "About " + visits };
export default function About() { return <form action={save}><button>go</button></form>; }`,
	})
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatal(err)
	}
	if out := logs(); strings.Contains(out, "KR7122") {
		t.Errorf("unexpected metadata warning:\n%s", out)
	}
	if head := headOf(readMetaDist(t, root, "index.html")); !strings.Contains(head, "<title>Shell</title>") {
		t.Errorf("layout title missing on a page that imports an action:\n%s", head)
	}
	if head := headOf(readMetaDist(t, root, "about/index.html")); !strings.Contains(head, "<title>About 1</title>") {
		t.Errorf("page title missing:\n%s", head)
	}
}

func TestActionStubModule(t *testing.T) {
	stub, ok := actionStubModule("/x/actions.ts", `"use server";
export async function save() {}
export const remove = async () => {};
export default async function run() {}`)
	if !ok {
		t.Fatal("not stubbed")
	}
	for _, want := range []string{"export { __a", "as remove }", "as save }", "export default __krateActionStub", "actions.ts cannot run"} {
		if !strings.Contains(stub, want) {
			t.Errorf("stub lacks %q:\n%s", want, stub)
		}
	}
	if _, ok := actionStubModule("/x/lib.ts", `export const a = "use server";`); ok {
		t.Error("a module without the directive was stubbed")
	}
}
