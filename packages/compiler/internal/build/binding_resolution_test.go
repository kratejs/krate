package build

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// A JSX tag names the binding of the module it is written in, not whatever
// declaration of that name the page's modules hold. These tests cover the
// shapes where the compiler used to resolve a tag (or a constant) by name.

// componentsProject builds files in a project inside examples/, so that
// @krate/components and @krate/runtime resolve from its node_modules. It
// returns the built HTML of each requested route and the build error.
func componentsProject(t *testing.T, files map[string]string, routes ...string) (map[string]string, error) {
	t.Helper()
	repoRoot, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	examples := filepath.Join(repoRoot, "examples")
	if _, err := os.Stat(filepath.Join(examples, "node_modules", "@krate", "components")); err != nil {
		skipOrFail(t, "examples workspace is not installed: "+err.Error())
	}
	root, err := os.MkdirTemp(examples, ".krate-binding-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(root) })
	writeProject(t, root, files)
	// Resolving the components barrel also visits Code's toolbar icons.
	seedThemeIcons(t, root, filepath.Join(repoRoot, "packages", "components", "src", "code"))
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Tailwind.Enabled = false
	cfg.Tailwind.Strict = false
	b := New(root, cfg)
	b.SetStderr(&strings.Builder{})
	if err := b.BuildAll(); err != nil {
		return nil, err
	}
	out := map[string]string{}
	for _, r := range routes {
		out[r] = readOut(t, cfg.OutDir, filepath.Join(r, "index.html"))
	}
	return out, nil
}

var (
	labelForRe = regexp.MustCompile(`<label[^>]*\bfor=([^ >]+)`)
	radioIDRe  = regexp.MustCompile(`<input type=radio[^>]*\bid=([^ >]+)`)
)

// checkTriggersWired fails when a CSS-signal trigger label points at no
// controller radio of the page.
func checkTriggersWired(t *testing.T, html string) {
	t.Helper()
	ids := map[string]bool{}
	for _, m := range radioIDRe.FindAllStringSubmatch(html, -1) {
		ids[m[1]] = true
	}
	labels := labelForRe.FindAllStringSubmatch(html, -1)
	if len(labels) == 0 {
		t.Fatalf("no trigger labels rendered:\n%s", html)
	}
	for _, m := range labels {
		if !ids[m[1]] {
			t.Errorf("trigger for=%s has no controller radio:\n%s", m[1], html)
		}
	}
}

// A package whose Tabs copies the library's (its own scope, same names) and
// a page that also imports the library for something else: the package's
// Tabs, Tabs.List and scope stay together.
const acmeTabsSrc = `import { createScope, createCSSChoice } from '@krate/runtime';
const TabsCtx = createScope<string>();
export function Tabs(props: any) {
  const tab = createCSSChoice<string>('', { as: 'tabs' });
  return <TabsCtx.Provider value={tab}><div class="acme-tabs">{props.children}</div></TabsCtx.Provider>;
}
export function TabsList(props: any) { return <div class="acme-tabs-list" role="tablist">{props.children}</div>; }
export function TabsTrigger(props: any) {
  const tab = TabsCtx.use();
  return <button class="acme-tabs-trigger" type="button" {...tab.trigger(props.value)}>{props.children}</button>;
}
export function TabsContent(props: any) {
  const tab = TabsCtx.use();
  return <div class="acme-tabs-content" {...tab.panel(props.value)}>{props.children}</div>;
}
Tabs.List = TabsList;
Tabs.Trigger = TabsTrigger;
Tabs.Content = TabsContent;
`

func TestSameNamedScopeComponentsFromTwoPackages(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"node_modules/@acme/ui/package.json": `{"name":"@acme/ui","type":"module","main":"src/index.ts"}`,
		"node_modules/@acme/ui/src/index.ts": "export * from './tabs';\n",
		"node_modules/@acme/ui/src/tabs.tsx": acmeTabsSrc,
		"src/pages/index.tsx": `import { Tabs } from '@acme/ui';
import * as K from '@krate/components';
export default function P() {
  return <main>
    <Tabs defaultValue="a"><Tabs.List><Tabs.Trigger value="a">A</Tabs.Trigger></Tabs.List><Tabs.Content value="a">pa</Tabs.Content></Tabs>
    <K.Badge>b</K.Badge>
  </main>;
}
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	for _, want := range []string{`class=acme-tabs>`, `class="acme-tabs-trigger`, `krate-badge`} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %s:\n%s", want, html)
		}
	}
	checkTriggersWired(t, html)
}

// An alias export of a local component named like a library component: the
// importer renders the local one.
func TestAliasExportIsNotReplacedByLibraryComponent(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/lib/d.tsx": `function LocalDialog(props: any) { return <div class="local-dialog">{props.children}</div>; }
export { LocalDialog as Dialog };
`,
		"src/pages/index.tsx": `import { Dialog } from '../lib/d';
import { Badge } from '@krate/components';
export default function P() { return <main><Dialog>hello</Dialog><Badge>b</Badge></main>; }
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	if !strings.Contains(html, "<div class=local-dialog>hello</div>") || strings.Contains(html, "krate-dialog") {
		t.Errorf("want the local Dialog:\n%s", html)
	}
}

// A page whose default export shares a name with a package export renders the
// page, not the package component.
func TestPageDefaultExportKeepsItsName(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/table.tsx": `import { Badge } from '@krate/components';
export default function Table() { return <main><h1>Table page</h1><Badge>b</Badge></main>; }
`,
	}, "table")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages["table"]
	if !strings.Contains(html, "<h1>Table page</h1>") || strings.Contains(html, "krate-table") {
		t.Errorf("want the page, not the library Table:\n%s", html)
	}
}

// A page constant does not replace a same-named constant that a component
// imports from another module.
func TestPageConstantDoesNotReplaceImportedConstant(t *testing.T) {
	html, _ := buildPlain(t, map[string]string{
		"src/lib/names.ts": "export var SHORT_NAMES = ['Jan', 'Feb'];\n",
		"src/lib/month.tsx": `import { SHORT_NAMES } from './names';
export function Month(props: { idx: number[] }) {
  var cols = props.idx.map((i) => ({ text: SHORT_NAMES[i] }));
  return <p>{cols.map((c) => <b>{c.text}</b>)}</p>;
}
`,
		"src/pages/index.tsx": `import { Month } from '../lib/month';
const SHORT_NAMES = [{ month: '2026-06-01' }];
export default function P() { return <main><Month idx={[0, 1]} /><i>{SHORT_NAMES.length}</i></main>; }
`,
	})
	if !strings.Contains(html, "<b>Jan</b><b>Feb</b>") || !strings.Contains(html, "<i>1</i>") {
		t.Errorf("each module must read its own SHORT_NAMES:\n%s", html)
	}
}

// Two modules export one name and are reached through `export *` barrels:
// each importer gets its own.
func TestStarReexportedExportsKeepTheirOwnBinding(t *testing.T) {
	html, logged := buildPlain(t, map[string]string{
		"src/lib/a.ts":   "export function dup() { return 'AAA'; }\n",
		"src/lib/b.ts":   "export function dup() { return 'BBB'; }\n",
		"src/lib/sa.ts":  "export * from './a';\n",
		"src/lib/sb.ts":  "export * from './b';\n",
		"src/lib/ca.tsx": "import { dup } from './sa';\nexport function Ca() { return <i>{dup()}</i>; }\n",
		"src/lib/cb.tsx": "import { dup as other } from './sb';\nexport function Cb() { return <u>{other()}</u>; }\n",
		"src/pages/index.tsx": "import { Ca } from '../lib/ca';\nimport { Cb } from '../lib/cb';\n" +
			"export default function P() { return <main><Ca /><Cb /></main>; }\n",
	})
	if !strings.Contains(html, "<i>AAA</i>") || !strings.Contains(html, "<u>BBB</u>") {
		t.Errorf("each module must keep its own dup:\n%s\nlog:\n%s", html, logged)
	}
	if strings.Contains(logged, "KR7116") {
		t.Errorf("the clash is resolved, no warning expected:\n%s", logged)
	}
}

// A module that wraps the library Dialog under the library's own name, through
// an aliased import: <KDialog> and <KDialog.Trigger> are the library's.
func TestAliasedImportInsideSameNamedWrapper(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/lib/dialog.tsx": `import { Dialog as KDialog } from '@krate/components';
export function Dialog(props: any) {
  return <section class="wrapper"><KDialog><KDialog.Trigger>Open</KDialog.Trigger><KDialog.Content>body</KDialog.Content></KDialog></section>;
}
`,
		"src/pages/index.tsx": `import { Dialog } from '../lib/dialog';
export default function P() { return <main><Dialog /></main>; }
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	if !strings.Contains(html, "class=wrapper") || !strings.Contains(html, "krate-dialog-trigger") {
		t.Errorf("want the wrapper around the library dialog:\n%s", html)
	}
	checkTriggersWired(t, html)
}

// A page-level aliased import: the parts answer to the alias, and the trigger
// labels point at the instance's radios.
func TestAliasedImportMemberParts(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import { Tabs as KTabs } from '@krate/components';
export default function P() {
  return <main><KTabs defaultValue="a"><KTabs.List><KTabs.Trigger value="a">A</KTabs.Trigger></KTabs.List><KTabs.Content value="a">pa</KTabs.Content></KTabs></main>;
}
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	checkTriggersWired(t, pages[""])
}

// `import * as K` of a subpath, then a part of a compound component.
func TestNamespaceImportCompoundMember(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"src/pages/index.tsx": `import * as K from '@krate/components/tooltip';
export default function P() { return <main><K.Tooltip content="tip"><K.Tooltip.Trigger>t</K.Tooltip.Trigger></K.Tooltip></main>; }
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	if !strings.Contains(pages[""], "krate-tooltip-trigger") {
		t.Errorf("tooltip trigger not rendered:\n%s", pages[""])
	}
}

// A scope component rendered by a helper that another build-time component
// renders (a helper module, a package component with a local helper).
func TestScopeComponentRenderedThroughHelpers(t *testing.T) {
	pages, err := componentsProject(t, map[string]string{
		"node_modules/@acme/widgets/package.json": `{"name":"@acme/widgets","type":"module","main":"src/index.tsx"}`,
		"node_modules/@acme/widgets/src/index.tsx": `import { Dialog, Tabs } from '@krate/components';
function Item(props: { title: string }) {
  return <Dialog label={props.title}><Dialog.Trigger>{props.title}</Dialog.Trigger><Dialog.Content>c</Dialog.Content></Dialog>;
}
function TabsPart() { return <Tabs defaultValue="a"><Tabs.List><Tabs.Trigger value="a">A</Tabs.Trigger></Tabs.List><Tabs.Content value="a">pa</Tabs.Content></Tabs>; }
export function ItemList() { return <ul><li><Item title="One" /></li><li><Item title="Two" /></li></ul>; }
export function Panel() { return <div class="panel"><TabsPart /></div>; }
`,
		"src/lib/section.tsx": `import { ItemList, Panel } from '@acme/widgets';
export function Section() { return <section><ItemList /><Panel /></section>; }
`,
		"src/pages/index.tsx": `import { Section } from '../lib/section';
export default function P() { return <main><Section /></main>; }
`,
	}, "")
	if err != nil {
		t.Fatalf("build: %v", err)
	}
	html := pages[""]
	if strings.Count(html, "krate-dialog-trigger") < 2 || !strings.Contains(html, "krate-tabs-trigger") {
		t.Errorf("want both dialogs and the tabs:\n%s", html)
	}
	checkTriggersWired(t, html)
}

// A createContext provider rendered from a module that is not the page: the
// parts read the value it provides, not the default.
func TestContextProviderInHelperModule(t *testing.T) {
	html, _ := buildPlain(t, map[string]string{
		"src/lib/menu.tsx": `import { createContext } from '@krate/runtime';
const MenuCtx = createContext({ id: '' });
export function Menu(props: any) { return <MenuCtx.Provider value={{ id: props.id }}><div class="menu">{props.children}</div></MenuCtx.Provider>; }
export function MenuTrigger(props: any) { const m = MenuCtx.useContext(); return <button id={m.id}>{props.children}</button>; }
Menu.Trigger = MenuTrigger;
`,
		"src/lib/side-menu.tsx": `import { Menu } from './menu';
export function SideMenu() { return <Menu id="side"><Menu.Trigger>Open</Menu.Trigger></Menu>; }
`,
		"src/pages/index.tsx": `import { Menu } from '../lib/menu';
import { SideMenu } from '../lib/side-menu';
export default function P() { return <main><Menu id="page"><Menu.Trigger>Open</Menu.Trigger></Menu><SideMenu /></main>; }
`,
	})
	if !strings.Contains(html, "<button id=page>") || !strings.Contains(html, "<button id=side>") {
		t.Errorf("each trigger must read its provider:\n%s", html)
	}
}

// A package component named like a built-in tag is the package's component.
func TestPackageComponentNamedLikeBuiltinLink(t *testing.T) {
	html, _ := buildPlain(t, map[string]string{
		"node_modules/@acme/ui/package.json": `{"name":"@acme/ui","type":"module","main":"src/index.ts"}`,
		"node_modules/@acme/ui/src/index.ts": "export * from './link';\n",
		"node_modules/@acme/ui/src/link.tsx": `export function Link(props: any) { return <a class="acme-link" href={props.href}>{props.children}</a>; }
`,
		"src/pages/index.tsx": `import { Link } from '@acme/ui';
export default function P() { return <p><Link href="#docs">docs</Link></p>; }
`,
	})
	if !strings.Contains(html, `<a class=acme-link href=#docs>docs</a>`) {
		t.Errorf("want the package Link:\n%s", html)
	}
}

// A part assigned from a module that a barrel lists later is still a part, not
// an external island.
func TestMemberPartFromLaterBarrelModule(t *testing.T) {
	html, _ := buildPlain(t, map[string]string{
		"node_modules/@acme/kit/package.json": `{"name":"@acme/kit","type":"module","main":"src/index.ts"}`,
		"node_modules/@acme/kit/src/index.ts": "export * from './alert';\nexport * from './title';\n",
		"node_modules/@acme/kit/src/alert.tsx": `import { Title } from './title';
export function Alert(props: any) { return <div class="alert">{props.children}</div>; }
Alert.Title = Title;
`,
		"node_modules/@acme/kit/src/title.tsx": `export function Title(props: any) { return <h2 class="title">{props.children}</h2>; }
`,
		"src/pages/index.tsx": `import { Alert } from '@acme/kit';
export default function P() { return <main><Alert><Alert.Title>T</Alert.Title></Alert></main>; }
`,
	})
	if !strings.Contains(html, `<div class=alert><h2 class=title>T</h2></div>`) {
		t.Errorf("want the part rendered at build time:\n%s", html)
	}
}
