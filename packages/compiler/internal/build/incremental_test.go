package build

import (
	"bytes"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

// incrementalFiles is a small app with the parts a production build keeps
// across runs: request-time pages under an async layout, a dynamic route,
// a static page, client components (island chunks and server render
// modules), a shared server component, a server action, Tailwind classes and
// an API route.
func incrementalFiles() map[string]string {
	return map[string]string{
		"src/components/Counter.tsx": counterClientSrc,
		"src/components/Badge.tsx": `"use client";
export default function Badge({ text }: { text: string }) { return <span class="badge px-2 text-sm">{text}</span>; }
`,
		"src/components/Card.tsx": `export default function Card({ title, children }: any) {
  return <section class="card rounded p-4"><h2 class="font-bold">{title}</h2>{children}</section>;
}
`,
		"src/server/actions.ts": `"use server";
export async function save(value: string) { return value.length; }
`,
		"src/styles.css": `@import "tailwindcss";
.card { border: 1px solid #ccc; }
`,
		"src/pages/(app)/_layout.tsx": `import "../../styles.css";
export default async function AppLayout({ children }: any) {
  const user = await Promise.resolve("guest");
  return <div class="app min-h-screen"><header class="flex gap-2">signed in as {user}</header>{children}</div>;
}
`,
		// A React-bound package whose components two pages in different
		// directories render (the second from the "second importer" step
		// on): one package boundary chunk, whichever page asks for it first.
		// The kept check names the first page's directory, while a clean
		// build asks from the page that builds first.
		"node_modules/@acme/widgets/package.json": `{"name":"@acme/widgets","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*"}}`,
		"node_modules/@acme/widgets/index.js": `"use client";
import { h } from "preact";
import { useState } from "preact/hooks";
import "./register.js";
export function Alpha() { const [n] = useState(1); return h("button", { class: "alpha" }, "alpha " + n); }
`,
		"node_modules/@acme/widgets/register.js": `globalThis.__acmeWidgets = (globalThis.__acmeWidgets || 0) + 1;
`,
		"src/pages/(app)/dashboard.tsx": `import Card from "../../components/Card";
import Counter from "../../components/Counter";
import Logo from "../../components/Logo";
import { save } from "../../server/actions";
export async function generateMetadata() { return { title: "Dash" }; }
export default async function Dashboard() {
  const n = await Promise.resolve(3);
  return <main><Logo /><Card title="Dashboard"><Counter start={n} label="clicks"><b>kids</b></Counter></Card><form action={save}><button>save</button></form></main>;
}
`,
		"src/pages/(app)/settings.tsx": `import Card from "../../components/Card";
import Badge from "../../components/Badge";
export default function Settings() {
  return <main><Card title="Settings"><Badge text="beta" /><p class="text-gray-600">Change your settings here.</p></Card></main>;
}
`,
		"src/pages/(app)/items/[id].tsx": `import Card from "../../../components/Card";
import { Alpha } from "@acme/widgets";
export default async function Item({ params }: any) {
  const id = await Promise.resolve(params.id);
  return <main><Card title={"Item " + id}><p class="italic">item page</p><Alpha /></Card></main>;
}
`,
		"src/pages/(app)/error.tsx": `"use client";
import { useState } from "react";
export default function Failed({ error }: any) {
  const [n, setN] = useState(0);
  return <div class="error-box"><p>{error.message}</p><button onClick={() => setN(n + 1)}>retry {n}</button></div>;
}
`,
		"src/pages/index.tsx": `import Toggle from "../components/Toggle";
import { siteName } from "../lib/site";
export const metadata = { title: siteName + " home" };
export default function Home() {
  return <main class="home text-center"><h1>Welcome home</h1><Toggle /><a href="/dashboard">dashboard</a></main>;
}
`,
		"src/pages/docs/[topic].tsx": `import Card from "../../components/Card";
import Badge from "../../components/Badge";
export async function generateStaticParams() { return [{ topic: "intro" }, { topic: "setup" }]; }
export default function Topic({ params }: any) {
  return <main><Card title={"Topic " + params.topic}><Badge text={params.topic} /><p class="leading-7">topic body</p></Card></main>;
}
`,
		// A custom hook of a React-lowered module: its caller is lowered
		// like React source while the hook module imports React.
		"src/lib/useLabel.ts": `import { useState } from "react";
export function useLabel() { const [text] = useState("on"); return { text }; }
`,
		"src/components/Toggle.tsx": `"use client";
import { useLabel } from "../lib/useLabel";
export default function Toggle() { const l = useLabel(); return <span class="toggle">{l.text}</span>; }
`,
		// An asset imported by a client component of a request-time page.
		"src/assets/dot.svg": `<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><circle cx="2" cy="2" r="2"/></svg>`,
		"src/components/Logo.tsx": `"use client";
import { useState } from "react";
import dot from "../assets/dot.svg?url";
export default function Logo() { const [n, setN] = useState(0); return <img class="logo" src={dot} alt="" onClick={() => setN(n + 1)} data-n={n} />; }
`,
		// Metadata from a constant of another module, and generateMetadata of
		// a request-time page.
		"src/lib/site.ts": `export const siteName = "Acme";
`,
		// A synchronous layout that wraps the pages under it in a client
		// provider: under a request-time page it renders per request.
		"src/components/Providers.tsx": `"use client";
import { createContext } from "react";
export const Theme = createContext("light");
export default function Providers({ children }: any) { return <Theme.Provider value="dark"><div class="providers">{children}</div></Theme.Provider>; }
`,
		"src/pages/(app)/items/_layout.tsx": `import Providers from "../../../components/Providers";
export default function ItemsLayout({ children }: any) { return <Providers>{children}</Providers>; }
`,
		"src/api/hello.ts": `export async function GET(req: Request) {
  return new Response("hello " + new URL(req.url).searchParams.get("name"));
}
`,
	}
}

// A production build replays what an earlier build made for inputs that did
// not change. After every kind of edit, the served output of that
// incremental build must be the output a clean build of the edited sources
// writes.
func TestIncrementalBuildMatchesCleanBuild(t *testing.T) {
	t.Parallel()
	b0, root := scProject(t, incrementalFiles())
	withPreact(t, root)
	b0.Cfg.Tailwind.Enabled = true
	b0.Cfg.Tailwind.EnabledSet = true
	cfg := b0.Cfg
	dist := filepath.Join(root, "dist")
	cache := filepath.Join(root, ".krate", "cache")

	build := func(label string, cached bool) *Builder {
		t.Helper()
		b := New(root, cfg)
		// The reference build keeps nothing across runs and replays nothing
		// within one.
		b.diskCache.enabled = cached
		b.OneShot = true
		b.Prof = NewProfiler(true)
		b.SetStderr(&bytes.Buffer{})
		if err := b.BuildAll(); err != nil {
			t.Fatalf("%s: BuildAll: %v", label, err)
		}
		return b
	}
	edit := func(rel, from, to string) func() {
		return func() {
			data, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(rel)))
			if err != nil {
				t.Fatal(err)
			}
			if !strings.Contains(string(data), from) {
				t.Fatalf("%s does not contain %q", rel, from)
			}
			writeProjectFile(t, root, rel, strings.Replace(string(data), from, to, 1))
		}
	}

	build("cold", true)
	steps := []struct {
		name string
		do   func()
		// replayed is a page whose cached result the incremental build must
		// use (the edit does not reach it); "" checks nothing.
		replayed string
	}{
		{"unchanged", func() {}, "dashboard"},
		{"page text", edit("src/pages/(app)/settings.tsx", "Change your settings here.", "Change your account settings here."), "dashboard"},
		{"shared server component", edit("src/components/Card.tsx", `<h2 class="font-bold">`, `<h2 class="font-bold title">`), "index"},
		{"client component", edit("src/components/Counter.tsx", `class="counter"`, `class="counter wide"`), "settings"},
		{"new tailwind class", edit("src/pages/index.tsx", `class="home text-center"`, `class="home text-center underline"`), "dashboard"},
		{"async layout", edit("src/pages/(app)/_layout.tsx", "signed in as", "logged in as"), "index"},
		{"async page text", edit("src/pages/(app)/dashboard.tsx", "<button>save</button>", "<button>save now</button>"), "index"},
		{"hook module", edit("src/lib/useLabel.ts", `import { useState } from "react";
export function useLabel() { const [text] = useState("on"); return { text }; }`, `export function useLabel() { return { text: "on" }; }`), "dashboard"},
		{"asset of a client component", edit("src/assets/dot.svg", `r="2"`, `r="1"`), "index"},
		{"metadata constant", edit("src/lib/site.ts", `"Acme"`, `"Acme Co"`), "dashboard"},
		{"generateMetadata", edit("src/pages/(app)/dashboard.tsx", `title: "Dash"`, `title: "Dashboard"`), "index"},
		{"provider of a sync layout", edit("src/components/Providers.tsx", `class="providers"`, `class="providers wide"`), "index"},
		{"server action", edit("src/server/actions.ts", "return value.length;", "return value.trim().length;"), ""},
		{"static params page", edit("src/pages/docs/[topic].tsx", "topic body", "topic text"), "dashboard"},
		{"api route", edit("src/api/hello.ts", `"hello "`, `"hi "`), "dashboard"},
		{"new page", func() {
			writeProjectFile(t, root, "src/pages/(app)/help.tsx", `import Card from "../../components/Card";
export default function Help() { return <main><Card title="Help"><p class="font-mono">read the docs</p></Card></main>; }
`)
		}, "dashboard"},
		{"removed page", func() {
			if err := os.Remove(filepath.Join(root, "src", "pages", "(app)", "settings.tsx")); err != nil {
				t.Fatal(err)
			}
		}, "dashboard"},
		{"second importer of a package", func() {
			edit("src/pages/(app)/dashboard.tsx", `import { save }`, `import { Alpha } from "@acme/widgets";
import { save }`)()
			edit("src/pages/(app)/dashboard.tsx", `</Counter></Card>`, `</Counter><Alpha /></Card>`)()
		}, "index"},
		{"css value", edit("src/styles.css", "border: 1px solid #ccc", "border: 1px solid #cdcdcd"), ""},
		{"rollback", func() {
			_ = os.Remove(filepath.Join(root, "src", "pages", "(app)", "help.tsx"))
			for rel, src := range incrementalFiles() {
				writeProjectFile(t, root, rel, src)
			}
		}, ""},
	}
	for _, st := range steps {
		st.do()
		inc := build(st.name+": incremental", true)
		if hits, _ := inc.diskCache.stats(); st.replayed != "" && hits == 0 {
			t.Errorf("%s: the incremental build replayed no page", st.name)
		}
		ph, pm := inc.diskCache.stats()
		eh, em := int64(0), int64(0)
		if inc.esbuildDisk != nil {
			eh, em = inc.esbuildDisk.hits.Load(), inc.esbuildDisk.misses.Load()
		}
		t.Logf("%s: pages %d hit / %d miss, esbuild %d hit / %d miss", st.name, ph, pm, eh, em)
		incOut := outputFiles(t, dist)
		incServer := serverOutputFiles(t, dist)

		// A clean build of the same sources with every cache off, with the
		// incremental chain's cache set aside for the next step.
		aside := cache + ".incremental"
		if err := os.Rename(cache, aside); err != nil {
			t.Fatal(err)
		}
		build(st.name+": clean", false)
		cleanOut := outputFiles(t, dist)
		cleanServer := serverOutputFiles(t, dist)
		if err := os.RemoveAll(cache); err != nil {
			t.Fatal(err)
		}
		if err := os.Rename(aside, cache); err != nil {
			t.Fatal(err)
		}

		for _, d := range diffTrees(incOut, cleanOut) {
			t.Errorf("%s: served file %s", st.name, d)
		}
		for _, d := range diffTrees(incServer, cleanServer) {
			t.Errorf("%s: server file %s", st.name, d)
		}
	}
}

// serverOutputFiles reads the server side of the build output (.krate),
// without the cache-like files a build keeps for itself.
func serverOutputFiles(t *testing.T, dist string) map[string][]byte {
	t.Helper()
	out := map[string][]byte{}
	dir := filepath.Join(dist, ".krate")
	_ = filepath.WalkDir(dir, func(p string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return nil
		}
		data, err := os.ReadFile(p)
		if err != nil {
			return nil
		}
		rel, _ := filepath.Rel(dir, p)
		if rel == "changes.json" {
			return nil
		}
		out[filepath.ToSlash(rel)] = data
		return nil
	})
	return out
}

// diffTrees lists the files only one side has and the files whose bytes
// differ.
func diffTrees(got, want map[string][]byte) []string {
	var out []string
	for name, data := range want {
		g, ok := got[name]
		switch {
		case !ok:
			out = append(out, name+" is missing from the incremental build")
		case !bytes.Equal(g, data):
			out = append(out, name+" differs from the clean build")
		}
	}
	for name := range got {
		if _, ok := want[name]; !ok {
			out = append(out, name+" is only in the incremental build")
		}
	}
	sort.Strings(out)
	return out
}

// With a lockfile, a page's cache key names the lockfile instead of every
// installed package file it imports: an edit of the lockfile rebuilds the
// page, and the entry lists project files only.
func TestPageCacheKeysInstalledPackagesByLockfile(t *testing.T) {
	t.Parallel()
	b0, root := scProject(t, map[string]string{
		"package.json":                       `{"name":"app","dependencies":{"fmt-name":"1.0.0"}}`,
		"pnpm-lock.yaml":                     "lockfileVersion: '9.0'\n",
		"node_modules/fmt-name/package.json": `{"name":"fmt-name","version":"1.0.0","main":"index.js"}`,
		"node_modules/fmt-name/index.js":     "export function fmtName(n) { return n.toUpperCase(); }\n",
		"src/pages/index.tsx": `import { fmtName } from "fmt-name";
export default async function Home() { const n = await Promise.resolve("ada"); return <main>{fmtName(n)}</main>; }
`,
	})
	cfg := b0.Cfg
	build := func() *Builder {
		t.Helper()
		b := New(root, cfg)
		b.OneShot = true
		b.SetStderr(&bytes.Buffer{})
		if err := b.BuildAll(); err != nil {
			t.Fatalf("BuildAll: %v", err)
		}
		return b
	}
	first := build()
	e, ok := first.diskCache.load(filepath.Join(root, "src", "pages", "index.tsx"))
	if !ok {
		t.Fatal("the page was not cached")
	}
	for _, d := range e.Deps {
		if strings.Contains(filepath.ToSlash(d), "/node_modules/") {
			t.Errorf("the entry lists the installed file %s", d)
		}
	}
	if hits, _ := build().diskCache.stats(); hits != 1 {
		t.Fatalf("an unchanged build replayed %d pages, want 1", hits)
	}
	writeProjectFile(t, root, "pnpm-lock.yaml", "lockfileVersion: '9.0'\n# fmt-name 1.0.1\n")
	if hits, _ := build().diskCache.stats(); hits != 0 {
		t.Error("a lockfile edit replayed the page")
	}
}

// A package boundary's chunk is named by the directory its specifier
// resolves from. Pages in different directories of one package resolve it
// alike, so the chunk is named from the package's root, not from the page
// that asked first: otherwise the name, the order of the island entries and
// the shared chunks would follow the order pages are built in, which a build
// that replays some pages changes.
func TestPackageBoundaryChunkResolvesFromPackageRoot(t *testing.T) {
	t.Parallel()
	files := incrementalFiles()
	files["src/pages/(app)/dashboard.tsx"] = strings.Replace(strings.Replace(files["src/pages/(app)/dashboard.tsx"],
		`import { save }`, "import { Alpha } from \"@acme/widgets\";\nimport { save }", 1), `</Counter></Card>`, `</Counter><Alpha /></Card>`, 1)
	b, root := scProject(t, files)
	withPreact(t, root)
	b.OneShot = true
	b.SetStderr(&bytes.Buffer{})
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	var found []islandEntry
	for _, e := range b.allIslandEntries() {
		if e.Boundary && strings.Contains(e.Source, "@acme/widgets") {
			found = append(found, e)
		}
	}
	if len(found) != 1 {
		t.Fatalf("want one boundary chunk for the package, got %d: %+v", len(found), found)
	}
	if found[0].ResolveDir != root {
		t.Errorf("the package boundary resolves from %s, want the package root %s", found[0].ResolveDir, root)
	}
	for _, dir := range []string{filepath.Join(root, "src", "pages", "(app)"), filepath.Join(root, "src", "pages", "(app)", "items"), root} {
		if got := b.packageResolveDir(dir); got != root {
			t.Errorf("packageResolveDir(%s) = %s, want %s", dir, got, root)
		}
	}
}
