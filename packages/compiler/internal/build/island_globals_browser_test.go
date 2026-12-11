package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// reactIconPackage is a React package a client component can import: its
// presence makes the component an external (Preact compat) island.
var reactIconPackage = map[string]string{
	"node_modules/fake-icons/package.json": `{"name":"fake-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}`,
	"node_modules/fake-icons/index.js": `import * as React from 'react';
export function HomeIcon(props) { return React.createElement('svg', Object.assign({ viewBox: '0 0 4 4' }, props)); }
`,
}

// islandBrowserCheck builds files with a React package installed, serves the
// output and runs testdata/<script> in the browser named by KRATE_BROWSER
// with the server's base URL. It returns the page's built HTML files by path
// through the callback before the browser runs.
func islandBrowserCheck(t *testing.T, files map[string]string, script string, built func(t *testing.T, b *Builder)) {
	t.Helper()
	e2eEnv(t)
	all := map[string]string{}
	for k, v := range reactIconPackage {
		all[k] = v
	}
	for k, v := range files {
		all[k] = v
	}
	b, root := scProject(t, all)
	withPreact(t, root)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	realReactFixture(t, root)
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if built != nil {
		built(t, b)
	}
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER to run")
	}
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	abs, err := filepath.Abs(filepath.Join("testdata", script))
	if err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", abs, browser, base).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") || strings.Contains(string(out), "browserType.launch") {
			requireE2E(t, "%s browser is not installed: %s", browser, out)
		}
		t.Fatalf("browser checks failed: %v\n%s", err, out)
	}
	t.Logf("%s", strings.TrimSpace(string(out)))
}

// <Link> in a client component that is an external island is a router link
// like any other: the anchor is marked for the router, which navigates
// without a document load.
func TestIslandLinkNavigatesClientSideBrowser(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/ui/Menu.tsx": `'use client';
import { HomeIcon } from 'fake-icons';
export default function Menu() {
  return <nav><HomeIcon className="icon" /><Link href="/two" id="go">Two</Link></nav>;
}
`,
		"src/pages/index.tsx": `import Menu from '../ui/Menu';
export default function One() { return <main><Menu /><h1>one</h1></main>; }
`,
		"src/pages/two.tsx": `export default function Two() { return <main><h1>two</h1></main>; }`,
	}
	islandBrowserCheck(t, files, "browser_island_link.mjs", func(t *testing.T, b *Builder) {
		html := readBuilt(t, filepath.Join(b.Cfg.OutDir, "index.html"))
		if !strings.Contains(html, "data-krate-link") {
			t.Errorf("the island's <Link> is a plain anchor in the prerender:\n%s", html)
		}
	})
}

// A client component that renders the built-in <Image> and also calls the DOM
// constructor `new Image()` keeps both meanings: the constructor is the
// browser's, not Krate's component.
func TestIslandDOMImageConstructorBrowser(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/ui/Probe.tsx": `'use client';
import { useEffect, useState } from 'react';
import { HomeIcon } from 'fake-icons';
export default function Probe() {
  const [made, setMade] = useState('waiting');
  useEffect(() => {
    const img = new Image();
    setMade(img instanceof HTMLImageElement ? 'constructor ok' : 'constructor wrong');
  }, []);
  return <p><HomeIcon /><span id="msg">{made}</span><Image src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="pic" width={10} height={10} /></p>;
}
`,
		"src/pages/index.tsx": `import Probe from '../ui/Probe';
export default function Home() { return <main><Probe /></main>; }
`,
	}
	islandBrowserCheck(t, files, "browser_island_image_ctor.mjs", nil)
}

// A server action passed to <form action> in a client page that is rendered
// per request is the form's action in the HTML the server sends, so the form
// posts with and without JavaScript.
func TestClientPageFormActionRenderedPerRequestBrowser(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"src/actions.ts": `'use server';
import { redirect } from '@krate/runtime/server';
export async function go(_fd: FormData) { redirect('/dest?from=go'); }
`,
		"src/pages/_layout.tsx": `export default async function Layout({ children }: { children: any }) {
  await Promise.resolve();
  return <div>{children}</div>;
}
`,
		"src/pages/index.tsx": `'use client';
import { useState } from 'react';
import { go } from '../actions';
export default function Page() {
  const [n] = useState(0);
  return <main><p>n={n}</p><form action={go}><button type="submit" id="send">send</button></form></main>;
}
`,
		"src/pages/dest.tsx": `export default function Dest() { return <p id="dest">dest</p>; }`,
	}
	islandBrowserCheck(t, files, "browser_client_form_action.mjs", nil)
}
