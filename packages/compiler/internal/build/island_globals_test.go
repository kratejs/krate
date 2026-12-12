package build

import (
	"path/filepath"
	"strings"
	"testing"
)

func TestInjectIslandTagsAliasesWhenNameIsAlsoAValue(t *testing.T) {
	src := "export default function P() { const i = new Image(); return <p><Image src=\"/a.png\" /><Link href=\"/x\">x</Link></p>; }"
	got := injectIslandTags(src)
	if !strings.Contains(got, "Image as __krateTag_Image") {
		t.Errorf("Image is not imported under an alias:\n%s", got)
	}
	if !strings.Contains(got, "<__krateTag_Image src") || strings.Contains(got, "<Image") {
		t.Errorf("the JSX tag is not rewritten:\n%s", got)
	}
	if !strings.Contains(got, "new Image()") {
		t.Errorf("the constructor call changed:\n%s", got)
	}
	if !strings.Contains(got, "import { Link, Image as __krateTag_Image }") || !strings.Contains(got, "<Link href") || !strings.Contains(got, "</Link>") {
		t.Errorf("Link, used only as a tag, keeps its name:\n%s", got)
	}
}

func TestInjectIslandTagsKeepsNameWhenOnlyTags(t *testing.T) {
	src := "export default () => <Image src=\"/a.png\" alt={window.Image ? 'x' : 'y'} />;"
	got := injectIslandTags(src)
	if !strings.HasPrefix(got, "import { Image } from") || !strings.Contains(got, "<Image src") {
		t.Errorf("a module that uses Image only as a tag changed:\n%s", got)
	}
}

func TestInjectServerGlobalsAliasesWhenNameIsAlsoAValue(t *testing.T) {
	src := "export default () => { const i = new Image(); return <Image src=\"/a.png\" />; };"
	got := injectServerGlobals(src)
	if !strings.HasPrefix(got, "import { Image as __krateTag_Image } from '@krate/runtime/server';\n") || !strings.Contains(got, "new Image()") || !strings.Contains(got, "<__krateTag_Image src") {
		t.Errorf("server globals shadow the Image constructor:\n%s", got)
	}
	if twice := injectServerGlobals(got); twice != got {
		t.Errorf("injecting twice changes the module:\n%s", twice)
	}
}

// A tag whose name a parameter or a local of its component binds is that
// binding, not the built-in one, however the binding is written.
func TestTagImportsLeavesBoundTagsAlone(t *testing.T) {
	for name, src := range map[string]string{
		"renamed parameter":   "export function Row({ icon: Icon, t }: { icon: any; t: string }) { return <p><Icon className=\"x\" />{t}</p>; }",
		"shorthand parameter": "export const Row = ({ Icon }) => <p>{Icon ? <Icon>a</Icon> : null}</p>;",
		"parameter":           "const row = (v: string, Icon: typeof List) => <Icon key={v} />;\nexport default () => <p>{row('a', List)}</p>;",
		"default value":       "export function Row({ icon: Icon = Star }) { return <Icon />; }",
		"tuple in a callback": "export default () => <p>{rows.map(([k, Icon]) => <i key={k}><Icon /></i>)}</p>;",
		"local on one line":   "export function Row({ icon }) { const Icon = icon; return <Icon />; }",
		"local":               "export function Row({ k }) {\n  const Icon = ICONS[k] ?? Star;\n  return <Icon />;\n}",
		"outer component":     "export function List({ icon: Icon }) { return <ul>{rows.map((r) => <li key={r}><Icon /></li>)}</ul>; }",
	} {
		if got := injectIslandTags(src); got != src {
			t.Errorf("%s: island module changed:\n%s", name, got)
		}
		if got := injectServerGlobals(src); got != src {
			t.Errorf("%s: server module changed:\n%s", name, got)
		}
	}
}

// One component of a module can bind the name while another renders the
// built-in tag.
func TestTagImportsPerScope(t *testing.T) {
	const row = "export function Row({ icon: Icon }) { return <p><Icon /></p>; }\n"
	const local = "export function Cell({ k }) {\n  const Icon = ICONS[k];\n  return <Icon />;\n}\n"
	src := row + local + "export default () => <p><Icon name=\"lucide:car\" /><Row /></p>;"
	if got, want := injectIslandTags(src), "import { Icon } from \"krate-island-tags\"; "+src; got != want {
		t.Errorf("the built-in <Icon> keeps its name, the bound ones shadow it:\n%s", got)
	}

	src = "export function Pic({ as: Image }) { return <Image>a</Image>; }\nexport default () => { const i = new Image(); return <Image src=\"/é.png\">b</Image>; };"
	want := "import { Image as __krateTag_Image } from \"krate-island-tags\"; export function Pic({ as: Image }) { return <Image>a</Image>; }\nexport default () => { const i = new Image(); return <__krateTag_Image src=\"/é.png\">b</__krateTag_Image>; };"
	got := injectIslandTags(src)
	if got != want {
		t.Errorf("only the built-in <Image> is renamed:\ngot  %s\nwant %s", got, want)
	}
	if twice := injectIslandTags(got); twice != got {
		t.Errorf("injecting twice changes the module:\n%s", twice)
	}
}

// A name that only a comment or a string repeats is not read as a value.
func TestTagImportsIgnoresNamesInText(t *testing.T) {
	src := "// The Image of the week.\nexport default () => <p title=\"Image\"><Image src=\"/a.png\" /></p>;"
	if got := injectServerGlobals(src); got != "import { Image } from '@krate/runtime/server';\n"+src {
		t.Errorf("Image is used only as a tag:\n%s", got)
	}
}

// A component passed as a prop renders under any local name in a page rendered
// per request and in the prerender of a client component, also the name of a
// built-in tag.
func TestComponentPropNamedLikeBuiltinTag(t *testing.T) {
	t.Parallel()
	e2eEnv(t)
	files := map[string]string{
		"src/ui/table.tsx": `const Dot = () => <svg data-x="dot" />;
const ICONS: any = { dot: Dot };
export function Table({ k }: any) {
  const Icon = ICONS[k];
  return <p id="table"><Icon /></p>;
}
`,
		"src/ui/parts.tsx": `export function Renamed({ icon: Icon }: any) { return <p id="renamed"><Icon /></p>; }
export function Local({ icon }: any) { const Icon = icon; return <p id="local"><Icon /></p>; }
export function Anchor() { return <p id="anchor"><Link href="/two">two</Link></p>; }
export function Linked({ as: Link }: any) { return <p id="linked"><Link /></p>; }
`,
		"src/ui/Client.tsx": `'use client';
import { HomeIcon } from 'fake-icons';
const rows: any[] = [['a', HomeIcon]];
export default function Client() {
  return <div>{rows.map(([k, Icon]) => <p key={k} id="client"><Icon data-x="home" /></p>)}</div>;
}
`,
		"src/pages/index.tsx": `import { Renamed, Local, Anchor, Linked } from '../ui/parts';
import { Table } from '../ui/table';
import Client from '../ui/Client';
export const dynamic = 'force-dynamic';
const Star = () => <svg data-x="star" />;
export default async function Home() {
  await Promise.resolve();
  return <main><Renamed icon={Star} /><Local icon={Star} /><Table k="dot" /><Anchor /><Linked as={Star} /><Client /></main>;
}
`,
	}
	for k, v := range reactIconPackage {
		files[k] = v
	}
	b, root := scProject(t, files)
	withPreact(t, root)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	realReactFixture(t, root)
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	_, _, html := getBody(t, base+"/")
	for id, want := range map[string]string{
		"renamed": `<svg data-x="star"`,
		"local":   `<svg data-x="star"`,
		"table":   `<svg data-x="dot"`,
		"anchor":  `<a href="/two"`,
		"linked":  `<svg data-x="star"`,
		"client":  `data-x="home"`,
	} {
		_, rest, ok := strings.Cut(html, `id="`+id+`"`)
		body, _, _ := strings.Cut(rest, "</p>")
		if !ok || !strings.Contains(body, want) {
			t.Errorf("#%s does not hold %s: %q", id, want, body)
		}
	}
	if t.Failed() {
		t.Logf("page:\n%s", html)
	}
}

// A CommonJS dependency of an external island that requires "react" (as
// use-sync-external-store/shim does for Radix's hydration check) gets the
// getServerSnapshot-aware server React while the build prerenders the island,
// so a browser-only branch behind the server snapshot is not taken and the
// island keeps its server HTML.
func TestExternalIslandPrerenderUsesServerSnapshotThroughRequire(t *testing.T) {
	t.Parallel()
	e2eEnv(t)
	files := map[string]string{
		"node_modules/fake-shim/package.json": `{"name":"fake-shim","version":"1.0.0","main":"index.js"}`,
		"node_modules/fake-shim/index.js": `var React = require('react');
exports.useSyncExternalStore = React.useSyncExternalStore;
`,
		"src/ui/Hydrated.tsx": `'use client';
import { useSyncExternalStore } from 'fake-shim';
import { HomeIcon } from 'fake-icons';
export default function Hydrated() {
  const hydrated = useSyncExternalStore(() => () => {}, () => true, () => false);
  return <p><HomeIcon />{hydrated ? window.innerWidth + ' wide' : 'server markup'}</p>;
}
`,
		"src/pages/index.tsx": `import Hydrated from '../ui/Hydrated';
export default function Home() { return <main><Hydrated /></main>; }
`,
	}
	for k, v := range reactIconPackage {
		files[k] = v
	}
	b, root := scProject(t, files)
	withPreact(t, root)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	realReactFixture(t, root)
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if strings.Contains(out, "KR8008") {
		t.Errorf("the island stays client-only:\n%s", out)
	}
	html := readBuilt(t, filepath.Join(b.Cfg.OutDir, "index.html"))
	if !strings.Contains(html, "server markup") {
		t.Errorf("the prerender does not hold the island's server markup:\n%s", html)
	}
}
