package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// clientBindingFiles is a site whose client components read values from
// helper modules: a router facade hook built on the runtime navigation hooks
// and called from modules that import neither React nor a runtime hook, a
// default import of a module constant, and a helper whose private constant
// shares its name with a local of the component that calls it.
var clientBindingFiles = map[string]string{
	"src/lib/nav.ts": `import { usePathname, useSearchParams, useRouter } from '@krate/runtime';
export function useLegacyRouter() {
  const pathname = usePathname();
  const search = useSearchParams();
  const r = useRouter();
  const query: Record<string, string> = {};
  search.forEach((v, k) => { query[k] = v; });
  const qs = search.toString();
  return { pathname, asPath: pathname + (qs ? '?' + qs : ''), query, push: (href: string) => r.push(href) };
}`,
	"src/components/shell.tsx": `'use client';
import { useLegacyRouter } from '../lib/nav';
export default function Shell({ children }: { children?: any }) {
  const router = useLegacyRouter();
  return <div><p data-probe="path">{router.asPath}</p>{children}<button id="push" onClick={() => router.push('/about/')}>go</button></div>;
}`,
	"src/components/greeter.tsx": `'use client';
import { useState } from 'react';
export default function Greeter({ who }: { who: { name?: string } }) {
  const [n, setN] = useState(0);
  return <button id="greet" data-probe="greet" onClick={() => setN(n + 1)}>{who.name ?? 'anon'} {n}</button>;
}`,
	"src/pages/index.tsx": `import { useLegacyRouter } from '../lib/nav';
import Shell from '../components/shell';
import Greeter from '../components/greeter';
export default function Home() {
  const { query } = useLegacyRouter();
  const who = { name: query.name };
  return <Shell><Greeter who={who} /></Shell>;
}`,
	"src/pages/about.tsx": `export default function About() { return <h1 data-probe="about">about</h1>; }`,

	"src/lib/settings.ts": `const settings = { label: 'Widget', step: 2 };
export default settings;`,
	"src/lib/limits.ts": `export default { max: 9 };`,
	"src/components/stepper.tsx": `'use client';
import { useState } from 'react';
import S from '../lib/settings';
import L from '../lib/limits';
export default function Stepper() {
  const [n, setN] = useState(0);
  return <button id="step" data-probe="step" onClick={() => setN(Math.min(n + S.step, L.max))}>{S.label} {n}</button>;
}`,
	"src/pages/settings.tsx": `import Stepper from '../components/stepper';
export default function SettingsPage() { return <main><Stepper /></main>; }`,

	"src/lib/fmt.ts": `const prefix = 'row-';
export function rowLabel(n: number) { return prefix + n; }`,
	"src/components/rows.tsx": `'use client';
import { useState } from 'react';
import { rowLabel } from '../lib/fmt';
export default function Rows() {
  const [n, setN] = useState(0);
  const prefix = n > 0 ? 'some:' : 'none:';
  return <button id="row" data-probe="row" onClick={() => setN(n + 1)}>{prefix} {rowLabel(n)}</button>;
}`,
	"src/pages/rows.tsx": `import Rows from '../components/rows';
export default function RowsPage() { return <main><Rows /></main>; }`,
}

// TestClientBindingsBuildTime checks the build output: a default import of a module constant is bound, and a helper's private
// constant does not take the place of a component local of the same name.
func TestClientBindingsBuildTime(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, clientBindingFiles)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, logs())
	}
	if page := readDistPage(t, root, "settings/index.html"); !strings.Contains(page, "Widget") {
		t.Errorf("the default-imported constant should render at build time:\n%s", page)
	}
	if js := hydrationScript(t, root, "settings/index.html"); strings.Contains(js, "S.step") || strings.Contains(js, "L.max") {
		t.Errorf("default imports should not stay unbound in the hydration script:\n%s", js)
	}
	if page := readDistPage(t, root, "rows/index.html"); !strings.Contains(page, "none:") || !strings.Contains(page, "row-") {
		t.Errorf("the component local and the helper constant should both render:\n%s", page)
	}
}

// TestBrowserClientBindings runs the site in a browser.
func TestBrowserClientBindings(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	b, root := scProject(t, clientBindingFiles)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	home := runProbes(t, browser, base+"/?name=ann", "#greet")
	if home.Before["path"] != "/?name=ann" || home.Before["greet"] != "ann 0" || home.After["greet"] != "ann 1" || len(home.Errors) > 0 {
		t.Errorf("router facade hook: %+v", home)
	}
	nav := runProbes(t, browser, base+"/", "#push")
	if nav.After["about"] != "about" || len(nav.Errors) > 0 {
		t.Errorf("router facade push: %+v", nav)
	}
	step := runProbes(t, browser, base+"/settings/", "#step")
	if step.Before["step"] != "Widget 0" || step.After["step"] != "Widget 2" || len(step.Errors) > 0 {
		t.Errorf("default import: %+v", step)
	}
	rows := runProbes(t, browser, base+"/rows/", "#row")
	if rows.Before["row"] != "none: row-0" || rows.After["row"] != "some: row-1" || len(rows.Errors) > 0 {
		t.Errorf("helper constant next to a component local: %+v", rows)
	}
}
