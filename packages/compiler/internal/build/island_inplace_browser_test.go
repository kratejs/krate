package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

// TestBrowserIslandMountInPlace: mounting an island hydrates the document as
// it is. The server-rendered children of a client component (a layout-level
// provider of a package around the page, the usual shape of a migrated
// Next.js app) stay in the document while it mounts: they are never taken
// out and put back. Chrome reports text that comes back after a web font
// changed its size as a second, later largest-contentful-paint, for content
// that was on screen all along. The same holds for children the component renders inside an element of its
// own, next to its own nodes, with text and a nested island among them, and
// for children below a component that suspends while it hydrates. The
// islands work after the mount: handlers run, the provider's context reaches
// the islands nested in its children, and a state change re-renders them.
// Children the first render in the browser leaves out go, as before.
func TestBrowserIslandMountInPlace(t *testing.T) {
	t.Parallel()
	e2eEnv(t)
	b, root := scProject(t, map[string]string{
		"node_modules/mode-kit/package.json": `{"name":"mode-kit","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*"}}`,
		// Like the theme providers of the ecosystem: a script sets the class
		// before first paint, and an effect writes it again on mount (remove,
		// then add), whether or not it changed.
		"node_modules/mode-kit/index.js": `"use client";
import { createContext, useContext, useState, useEffect, createElement as h } from "react";
const Ctx = createContext({ mode: "none", setMode() {} });
export function ModeProvider({ initial, children }) {
  const [mode, setMode] = useState(initial);
  useEffect(() => {
    const c = document.documentElement.classList;
    c.remove("day", "night");
    c.add(mode);
  }, [mode]);
  return h(Ctx.Provider, { value: { mode, setMode } },
    h("script", { dangerouslySetInnerHTML: { __html: "document.documentElement.classList.add(" + JSON.stringify(initial) + ")" } }),
    children);
}
export function useMode() { return useContext(Ctx); }
`,
		"src/components/frame.tsx": `'use client';
export function Frame({ children }: any) { return <>{children}</>; }
`,
		"src/components/toggle.tsx": `'use client';
import { useMode } from 'mode-kit';
export function ModeToggle() {
  const { mode, setMode } = useMode();
  return <button id="toggle" onClick={() => setMode(mode === 'day' ? 'night' : 'day')}>mode {mode}</button>;
}
`,
		"src/components/badge.tsx": `'use client';
import { useState } from 'react';
import { useMode } from 'mode-kit';
export function Badge({ id }: any) {
  const { mode } = useMode();
  const [n, setN] = useState(0);
  return <button id={id} onClick={() => setN(n + 1)}>{mode}:{n}</button>;
}
`,
		"src/components/counter.tsx": `'use client';
import { useState } from 'react';
export function Counter() {
  const [n, setN] = useState(0);
  return <button id="count" onClick={() => setN(n + 1)}>count {n}</button>;
}
`,
		"src/components/box.tsx": `'use client';
import { useState } from 'react';
export function Box({ children }: any) {
  const [n, setN] = useState(0);
  return <section id="box"><p id="own-a" onClick={() => setN(n + 1)}>own {n}</p><div id="inner"><p id="own-b">before</p>{children}<p id="own-c">after</p></div></section>;
}
`,
		// Gate suspends while the component hydrates, until the test lets it
		// through: the children and the side it renders wait with it.
		"src/components/late.tsx": `'use client';
import { useState } from 'react';
let ready = false;
let wait: Promise<void> | null = null;
function Gate({ children }: any) {
  if (typeof window !== 'undefined' && !ready) {
    if (!wait) wait = new Promise<void>((done) => { (window as any).__openLate = () => { ready = true; done(); }; });
    throw wait;
  }
  return <div id="gate">{children}</div>;
}
export function Late({ side, children }: any) {
  const [n, setN] = useState(0);
  return <div id="late"><button id="late-btn" onClick={() => setN(n + 1)}>late {n}</button><Gate>{children}<aside id="aside">{side}</aside></Gate></div>;
}
`,
		// The first render in the browser leaves out the children the server
		// rendered, inside an element and directly in the island.
		"src/components/skip.tsx": `'use client';
const client = typeof window !== 'undefined';
export function SkipIn({ children }: any) { return <div id="skip">{client ? <p id="instead-a">client a</p> : children}</div>; }
export function SkipOut({ children }: any) { return client ? <p id="instead-b">client b</p> : children; }
`,
		"src/pages/_layout.tsx": `import { ModeProvider } from 'mode-kit';
import { Frame } from '../components/frame';
import { ModeToggle } from '../components/toggle';
const css = '@font-face{font-family:Fx;src:url(/fonts/fx.woff2) format("woff2");font-display:swap}body{margin:0;font:16px/1.4 sans-serif}#lead{font:22px/1.4 Fx,sans-serif;max-width:700px}.night{background:#111;color:#eee}';
export default async function Layout({ children }: any) {
  await Promise.resolve();
  return <ModeProvider initial="day"><style dangerouslySetInnerHTML={{ __html: css }} /><Frame>{children}<ModeToggle /></Frame></ModeProvider>;
}
`,
		"src/pages/index.tsx": `import { Badge } from '../components/badge';
import { Counter } from '../components/counter';
const lead = 'This paragraph is the largest text on the page, so the browser reports it as the largest contentful paint. It was rendered on the server and must be painted once.';
export default async function Page() {
  await Promise.resolve();
  return <>
    <header id="top"><b>Fixture</b></header>
    <main id="main"><h1 id="hero">One paint</h1><p id="lead">{lead}</p><Badge id="badge" /><Counter /></main>
    <footer id="foot">footer text</footer>
  </>;
}
`,
		"src/pages/boxed/index.tsx": `import { Badge } from '../../components/badge';
import { Box } from '../../components/box';
const lead = 'This paragraph is the largest text on the page, so the browser reports it as the largest contentful paint. It sits inside an element a client component renders.';
async function Kids() { await Promise.resolve(); return <>loose text<Badge id="badge" /><p id="lead">{lead}</p><p id="tail">tail</p></>; }
export default async function Page() {
  await Promise.resolve();
  return <Box><Kids /></Box>;
}
`,
		"src/pages/late/index.tsx": `import { Badge } from '../../components/badge';
import { Late } from '../../components/late';
const lead = 'This paragraph is the largest text on the page, so the browser reports it as the largest contentful paint. The component around it waits for a lazy part.';
async function Kids() { await Promise.resolve(); return <><p id="lead">{lead}</p><div id="deep"><Badge id="badge" /></div></>; }
async function Side() { await Promise.resolve(); return <Badge id="side" />; }
export default async function Page() {
  await Promise.resolve();
  return <Late side={<Side />}><Kids /></Late>;
}
`,
		"src/pages/skip/index.tsx": `import { SkipIn, SkipOut } from '../../components/skip';
async function A() { await Promise.resolve(); return <><p id="gone-a">server a</p><b>more a</b></>; }
async function B() { await Promise.resolve(); return <><p id="gone-b">server b</p><b>more b</b></>; }
export default async function Page() {
  await Promise.resolve();
  return <main id="main"><SkipIn><A /></SkipIn><SkipOut><B /></SkipOut><p id="kept">kept</p></main>;
}
`,
	})
	// A web font for the paragraph: the test lets it arrive after first paint.
	repo, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	font, err := os.ReadFile(filepath.Join(repo, "packages", "base-docs-theme", "src", "fonts", "jetbrains-mono.woff2"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(root, "public", "fonts"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "public", "fonts", "fx.woff2"), font, 0644); err != nil {
		t.Fatal(err)
	}
	b.Cfg.PublicDir = filepath.Join(root, "public")
	withPreact(t, root)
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
	status, _, html := getBody(t, base+"/")
	if status != 200 {
		t.Fatalf("status %d:\n%s", status, html)
	}
	// The page is the server children of the provider island: its nodes sit
	// between the slot's comments, with the nested islands inside.
	for _, re := range []string{
		`<!--krate-island:\{[^>]*"e":"ModeProvider"`,
		`<!--krate-slot:[0-9a-z]+--><header id="top">.*<p id="lead">.*<!--krate-island:\{[^>]*"e":"Badge".*<footer id="foot">footer text</footer><!--/krate-slot:[0-9a-z]+-->`,
		`<button id="count">count 0</button>`,
	} {
		if !regexp.MustCompile(re).MatchString(html) {
			t.Errorf("server HTML does not match %s:\n%s", re, html)
		}
	}
	if status, _, boxed := getBody(t, base+"/boxed/"); status != 200 || !regexp.MustCompile(`<div id="inner"><p id="own-b">before</p><!--krate-slot:[0-9a-z]+-->loose text<!--krate-island:`).MatchString(boxed) {
		t.Errorf("/boxed/ (status %d) does not render the children inside the component's element:\n%s", status, boxed)
	}

	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		return
	}
	if !canStopInProcessServer {
		t.Skip("in-process server needs a unix host")
	}
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	script, err := filepath.Abs(filepath.Join("testdata", "browser_island_inplace.mjs"))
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
	t.Logf("%s", out)
}
