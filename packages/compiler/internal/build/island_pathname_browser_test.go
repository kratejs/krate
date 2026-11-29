package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// islandPathnameFiles is a layout whose "use client" nav imports a React
// package (an icon set), so it renders as a Preact compat island, and marks
// the link of usePathname() active.
var islandPathnameFiles = map[string]string{
	"node_modules/fake-icons/package.json": `{"name":"fake-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}`,
	"node_modules/fake-icons/index.js": `import * as React from 'react';
export function HomeIcon(props) { return React.createElement('svg', Object.assign({ viewBox: '0 0 4 4' }, props)); }
`,
	"src/ui/Nav.tsx": `'use client';
import { usePathname } from '@krate/runtime';
import { HomeIcon } from 'fake-icons';
const links = ['/dash', '/dash/b', '/dash/zz'];
export default function Nav() {
  const pathname = usePathname();
  return <nav><HomeIcon className="icon" /><span id="pn">{pathname}</span>
    {links.map((href) => <a key={href} href={href} className={pathname === href ? 'active' : 'idle'}>{href}</a>)}</nav>;
}
`,
	"src/pages/dash/_layout.tsx": `import Nav from '../../ui/Nav';
export default function Layout({ children }: { children: any }) { return <div><Nav />{children}</div>; }
`,
	"src/pages/dash/index.tsx": `export default function Home() { return <p>home</p>; }`,
	"src/pages/dash/b.tsx":     `export default function B() { return <p>b</p>; }`,
	"src/pages/dash/[id]/index.tsx": `export const dynamic = 'force-dynamic';
export default async function Item({ params }: any) { const { id } = await params; return <p>{id}</p>; }
`,
}

// The server render of a React-model island used to see "/" for
// usePathname(): prerendered pages marked no link active and hydration,
// which keeps server attributes, never fixed the class.
func TestReactPackageIslandPathnameBrowser(t *testing.T) {
	t.Parallel()
	e2eEnv(t)
	b, root := scProject(t, islandPathnameFiles)
	withPreact(t, root)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	realReactFixture(t, root)
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	for page, want := range map[string]string{"dash/index.html": "/dash", "dash/b/index.html": "/dash/b"} {
		html := readBuilt(t, filepath.Join(b.Cfg.OutDir, filepath.FromSlash(page)))
		if !strings.Contains(html, "<span id=pn>"+want+"</span>") && !strings.Contains(html, `<span id="pn">`+want+"</span>") {
			t.Errorf("%s: the island prerender does not show %s:\n%s", page, want, html)
		}
		if strings.Contains(html, "data-krate-rerender") {
			t.Errorf("%s: a page whose path is known must hydrate, not re-render", page)
		}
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
	script, err := filepath.Abs(filepath.Join("testdata", "browser_island_pathname.mjs"))
	if err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", script, browser, base).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") || strings.Contains(string(out), "browserType.launch") {
			requireE2E(t, "%s browser is not installed: %s", browser, out)
		}
		t.Fatalf("browser checks failed: %v\n%s", err, out)
	}
	t.Logf("%s", strings.TrimSpace(string(out)))
}
