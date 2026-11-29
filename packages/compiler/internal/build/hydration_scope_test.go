package build

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// hydrationScopeFiles is a site whose hydration scripts register client
// component props computed from values that only exist where the parent
// component runs: the params of a component rendered at build time inside a
// list, and the destructured result of a custom hook in a page.
var hydrationScopeFiles = map[string]string{
	"src/components/fancy-link.tsx": `import { AnchorHTMLAttributes } from 'react';
export default function FancyLink({ href, ...rest }: AnchorHTMLAttributes<HTMLAnchorElement>) {
  const internal = href && href.startsWith('/');
  if (internal) return <Link class="fancy" href={href} {...rest} />;
  return <a class="fancy" href={href} target="_blank" {...rest} />;
}`,
	"src/components/badge.tsx": `export default function Badge({ label }: { label: string }) {
  return <span class="badge" data-probe={'badge-' + label}>{label}</span>;
}`,
	"src/components/card.tsx": `import Link from './fancy-link';
import Badge from './badge';
export default function Card({ title, href }: { title: string; href: string }) {
  return <div class="card"><Link href={href} aria-label={` + "`Open ${title}`" + `}><Badge label={title} /></Link></div>;
}`,
	"src/components/counter.tsx": `'use client';
import { useState } from 'react';
export default function Counter() {
  const [n, setN] = useState(0);
  return <button id="inc" data-probe="count" onClick={() => setN(n + 1)}>{n}</button>;
}`,
	"src/components/greeter.tsx": `'use client';
import { useState } from 'react';
export default function Greeter({ who }: { who: { name: string } }) {
  const [n, setN] = useState(0);
  return <button id="greet" data-probe="greet" onClick={() => setN(n + 1)}>{who.name} {n}</button>;
}`,
	"src/lib/session.ts": `export function useSession() {
  return { user: { name: 'ann' } };
}`,
	"src/pages/index.tsx": `import Card from '../components/card';
import Counter from '../components/counter';
const rows = [{ title: 'Alpha', href: '/a' }, { title: 'Beta', href: 'https://example.com/b' }];
export default function Home() {
  return <main>{rows.map((r) => <Card key={r.title} title={r.title} href={r.href} />)}<Counter /></main>;
}`,
	"src/pages/a.tsx": `export default function A() { return <h1>a</h1>; }`,
	"src/pages/hook.tsx": `import { useSession } from '../lib/session';
import Greeter from '../components/greeter';
export default function HookPage() {
  const { user } = useSession();
  const who = { name: user.name.toUpperCase() };
  return <main><Greeter who={who} /></main>;
}`,
}

// TestHydrationPropsUseBuildTimeValues checks that a props registration never
// names a param of a component rendered at build time: the values are folded
// to literals, and a destructured custom hook result is declared where the
// registration reads it.
func TestHydrationPropsUseBuildTimeValues(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, hydrationScopeFiles)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, logs())
	}
	home := hydrationScript(t, root, "index.html")
	if strings.Contains(home, "${title}") || !strings.Contains(home, `"Open Alpha"`) {
		t.Errorf("index registration should hold the folded aria-label, not a read of Card's title:\n%s", home)
	}
	hook := hydrationScript(t, root, "hook/index.html")
	if !strings.Contains(hook, "useSession") && !strings.Contains(hook, "{user:") {
		t.Errorf("hook page should replay the destructured hook call:\n%s", hook)
	}
}

// hydrationScript returns the page's own hydration script (not the shared
// runtime chunk).
func hydrationScript(t *testing.T, root, page string) string {
	t.Helper()
	html := readDistPage(t, root, page)
	var out strings.Builder
	for _, part := range strings.Split(html, "<script src=")[1:] {
		src := strings.Trim(strings.Fields(strings.SplitN(part, ">", 2)[0])[0], `"/`)
		if strings.HasPrefix(src, "chunks/") {
			continue
		}
		data, err := os.ReadFile(filepath.Join(root, "dist", filepath.FromSlash(src)))
		if err != nil {
			t.Fatal(err)
		}
		out.Write(data)
	}
	return out.String()
}

// TestBrowserHydrationPropsScope runs the pages in a browser: hydration must
// not throw a ReferenceError and the client components stay interactive.
func TestBrowserHydrationPropsScope(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	b, root := scProject(t, hydrationScopeFiles)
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
	home := runProbes(t, browser, base+"/", "#inc")
	if home.Before["count"] != "0" || home.After["count"] != "1" || home.After["badge-Alpha"] != "Alpha" || len(home.Errors) > 0 {
		t.Errorf("index: %+v", home)
	}
	hook := runProbes(t, browser, base+"/hook/", "#greet")
	if hook.Before["greet"] != "ANN 0" || hook.After["greet"] != "ANN 1" || len(hook.Errors) > 0 {
		t.Errorf("hook page: %+v", hook)
	}
}

type probeResult struct {
	Before, After map[string]string
	Errors        []string
}

// runProbes runs testdata/hydration_scope.mjs against url.
func runProbes(t *testing.T, browser, url string, clicks ...string) probeResult {
	t.Helper()
	script, err := filepath.Abs(filepath.Join("testdata", "hydration_scope.mjs"))
	if err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("node", append([]string{script, url, browser}, clicks...)...).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") {
			requireE2E(t, "%s browser is not installed: %s", browser, out)
		}
		t.Fatalf("browser script failed: %v\n%s", err, out)
	}
	var res probeResult
	lines := strings.Split(strings.TrimSpace(string(out)), "\n")
	if err := json.Unmarshal([]byte(lines[len(lines)-1]), &res); err != nil {
		t.Fatalf("parsing browser output: %v\n%s", err, out)
	}
	return res
}

// runtimeAliasFiles imports runtime hooks under an alias, and exports a
// project hook under a runtime hook's name while calling that runtime hook.
var runtimeAliasFiles = map[string]string{
	"src/lib/nav.ts": `import { useRouter as useAppRouter, usePathname } from '@krate/runtime';
export function useNav() {
  const r = useAppRouter();
  const pathname = usePathname();
  return { pathname, go: (href: string) => r.push(href) };
}`,
	"src/lib/nav2.ts": `import { useRouter, usePathname } from '@krate/runtime';
function useNavImpl() {
  const r = useRouter();
  const pathname = usePathname();
  return { pathname, go: (href: string) => r.push(href) };
}
export { useNavImpl as useRouter };`,
	"src/pages/index.tsx": `'use client';
import { useState } from 'react';
import { useNav } from '../lib/nav';
export default function Home() {
  const nav = useNav();
  const [n, setN] = useState(0);
  return <main><p data-probe="path">{nav.pathname}</p><button id="inc" data-probe="count" onClick={() => setN(n + 1)}>{n}</button><button id="go" onClick={() => nav.go('/about')}>go</button></main>;
}`,
	"src/pages/shadow.tsx": `'use client';
import { useState } from 'react';
import { useRouter } from '../lib/nav2';
export default function Shadow() {
  const nav = useRouter();
  const [n, setN] = useState(0);
  return <main><p data-probe="path">{nav.pathname}</p><button id="inc" data-probe="count" onClick={() => setN(n + 1)}>{n}</button></main>;
}`,
	"src/pages/about.tsx": `export default function About() { return <h1 data-probe="about">about</h1>; }`,
}

// TestBrowserRuntimeHookAliases checks that aliased runtime hook imports keep
// their binding in the browser and that a project hook exported under a
// runtime hook's name does not call itself.
func TestBrowserRuntimeHookAliases(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	b, root := scProject(t, runtimeAliasFiles)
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
	home := runProbes(t, browser, base+"/", "#inc")
	if home.Before["path"] != "/" || home.After["count"] != "1" || len(home.Errors) > 0 {
		t.Errorf("aliased import: %+v", home)
	}
	nav := runProbes(t, browser, base+"/", "#go")
	if nav.After["about"] != "about" || len(nav.Errors) > 0 {
		t.Errorf("navigating through the aliased router: %+v", nav)
	}
	shadow := runProbes(t, browser, base+"/shadow/", "#inc")
	if shadow.Before["path"] != "/shadow/" && shadow.Before["path"] != "/shadow" || shadow.After["count"] != "1" || len(shadow.Errors) > 0 {
		t.Errorf("export alias: %+v", shadow)
	}
}

// TestBuildTimePropUnknownIsReported checks that a client component prop the
// build cannot determine is reported (KR8357) at its source line and
// registered as undefined instead of a read of a missing binding.
func TestBuildTimePropUnknownIsReported(t *testing.T) {
	t.Parallel()
	files := map[string]string{}
	for k, v := range hydrationScopeFiles {
		files[k] = v
	}
	files["src/components/card.tsx"] = `import Link from './fancy-link';
import Badge from './badge';
export default function Card({ title, href }: { title: string; href: string }) {
  const stamp = new Date().getTime();
  return <div class="card"><Link href={href} aria-label={title + stamp}><Badge label={title} /></Link></div>;
}`
	b, root := scProject(t, files)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if strings.Count(out, "KR8357") != 1 || !strings.Contains(out, "card.tsx:5:") {
		t.Errorf("want one KR8357 warning at card.tsx:5:\n%s", out)
	}
	home := hydrationScript(t, root, "index.html")
	if strings.Contains(home, "stamp") || !strings.Contains(home, `"aria-label":void 0`) {
		t.Errorf("registration should hold undefined for the unknown prop:\n%s", home)
	}
}
