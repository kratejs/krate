package build

import (
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

func regexpMatch(pattern, s string) bool { return regexp.MustCompile(pattern).MatchString(s) }

// iconFactoryFixture writes a stand-in for lucide-react: icons made by a
// factory function, which Krate cannot compile into a layout.
func iconFactoryFixture(t *testing.T, root string) {
	t.Helper()
	writeProjectFile(t, root, "node_modules/factory-icons/package.json", `{"name":"factory-icons","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}`)
	writeProjectFile(t, root, "node_modules/factory-icons/index.js", `
		import { forwardRef, createElement } from 'react';
		const createIcon = (name, paths) => {
			const Icon = forwardRef((props, ref) => createElement('svg', { ref, className: 'icon icon-' + name + (props.className ? ' ' + props.className : '') }, paths.map((d) => createElement('path', { d, key: d }))));
			Icon.displayName = name;
			return Icon;
		};
		export const MenuIcon = createIcon('menu', ['M4 12h16']);
	`)
}

// TestLayoutRendersFactoryIcon: an icon a layout cannot compile (KR8030 in a
// layout before) runs as an island, as the same icon does in a page.
func TestLayoutRendersFactoryIcon(t *testing.T) {
	t.Parallel()
	for _, directive := range []string{"", "'use client';\n"} {
		root := t.TempDir()
		cfg := setupIslandProject(t, root, true)
		iconFactoryFixture(t, root)
		writeProjectFile(t, root, "src/pages/dash/_layout.tsx", directive+`
			import { useState } from 'react';
			import { MenuIcon } from 'factory-icons';
			export default function Layout({ children }) {
				const [open, setOpen] = useState(false);
				return <div id="shell"><button onClick={() => setOpen(!open)}><MenuIcon className="h-6" /> {open ? 'open' : 'closed'}</button>{children}</div>;
			}
		`)
		writeProjectFile(t, root, "src/pages/dash/index.tsx", `export default function Page() { return <h1>dash page</h1>; }`)
		out, err := captureBuild(New(root, cfg))
		if err != nil {
			t.Fatalf("%q: BuildAll: %v\n%s", directive, err, out)
		}
		html := readBuilt(t, filepath.Join(cfg.OutDir, "dash", "index.html"))
		for _, want := range []string{`id="shell"`, `class="icon icon-menu h-6"`, `<h1>dash page</h1>`} {
			if !strings.Contains(html, want) {
				t.Errorf("%q: page is missing %q:\n%s", directive, want, html)
			}
		}
	}
}

// overlayFixture writes a stand-in for react-aria's OverlayProvider: a provider
// that renders an element of its own around its children.
func overlayFixture(t *testing.T, root string) {
	t.Helper()
	writeProjectFile(t, root, "node_modules/overlay-kit/package.json", `{"name":"overlay-kit","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}`)
	writeProjectFile(t, root, "node_modules/overlay-kit/index.js", `
		import React from 'react';
		const Ctx = React.createContext(null);
		export function OverlayProvider({ children }) {
			const [modals] = React.useState(() => []);
			return React.createElement(Ctx.Provider, { value: modals }, React.createElement('div', { 'data-overlay-container': true }, children));
		}
	`)
}

// TestLayoutProviderMarkupWrapsPage: a layout whose body is only a provider
// that renders markup around {children} (KR8016) renders the page inside
// that markup, as Next.js does, instead of dropping it.
func TestLayoutProviderMarkupWrapsPage(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	overlayFixture(t, root)
	writeProjectFile(t, root, "src/pages/_layout.tsx", `
		import { OverlayProvider } from 'overlay-kit';
		export default function Layout({ children }) {
			return <OverlayProvider>{children}</OverlayProvider>;
		}
	`)
	writeProjectFile(t, root, "src/pages/index.tsx", `export default function Home() { return <h1>Home content</h1>; }`)
	out, err := captureBuild(New(root, cfg))
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if !strings.Contains(out, "KR8016") || strings.Contains(out, "does not render {children}") || strings.Contains(out, "did not render them") {
		t.Errorf("want the KR8016 note and no dropped-children warning:\n%s", out)
	}
	html := readBuilt(t, filepath.Join(cfg.OutDir, "index.html"))
	if !regexpMatch(`<div data-overlay-container="?true"?><!--kl:[^>]*--><h1>Home content</h1><!--/kl:[^>]*--></div>`, html) {
		t.Fatalf("the page must render inside the provider's markup:\n%s", html)
	}
	if strings.Contains(html, "krate-provider-") {
		t.Fatalf("provider markers leaked:\n%s", html)
	}
}

// TestLayoutClientShellAroundChildren: a stateful client component of the
// project around {children} in a synchronous layout keeps the page and says
// how to keep the shell interactive.
func TestLayoutClientShellAroundChildren(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	iconFactoryFixture(t, root)
	writeProjectFile(t, root, "src/components/Shell.tsx", `
		'use client';
		import { useState } from 'react';
		import { MenuIcon } from 'factory-icons';
		export function Shell({ children }) {
			const [open, setOpen] = useState(false);
			return <div id="shell"><button onClick={() => setOpen(!open)}><MenuIcon /></button><main>{children}</main></div>;
		}
	`)
	writeProjectFile(t, root, "src/pages/_layout.tsx", `
		import { Shell } from '../components/Shell';
		export default function Layout({ children }) {
			return <Shell>{children}</Shell>;
		}
	`)
	writeProjectFile(t, root, "src/pages/index.tsx", `export default function Home() { return <h1>Home content</h1>; }`)
	out, err := captureBuild(New(root, cfg))
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if !strings.Contains(out, "make the layout async") || strings.Contains(out, "children is not defined") || strings.Contains(out, "does not render {children}") {
		t.Errorf("want the async-layout hint and no false warnings:\n%s", out)
	}
	html := readBuilt(t, filepath.Join(cfg.OutDir, "index.html"))
	if !regexpMatch(`<div id="?shell"?>.*<main><!--kl:[^>]*--><h1>Home content</h1>`, html) {
		t.Fatalf("the page must render inside the shell:\n%s", html)
	}
}

// TestLayoutProviderServerDataKeepsPage: a provider whose props call
// server-only code (a database query) cannot reach the browser. The layout
// still renders the page, and the warning names the import.
func TestLayoutProviderServerDataKeepsPage(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	writeProjectFile(t, root, "node_modules/cache-config/package.json", `{"name":"cache-config","version":"1.0.0","main":"index.js","peerDependencies":{"react":"*"}}`)
	writeProjectFile(t, root, "node_modules/cache-config/index.js", `
		import React from 'react';
		const Ctx = React.createContext({});
		export function CacheConfig({ value, children }) { return React.createElement(Ctx.Provider, { value }, children); }
	`)
	writeProjectFile(t, root, "node_modules/db-driver/package.json", `{"name":"db-driver","version":"1.0.0","main":"index.js"}`)
	writeProjectFile(t, root, "node_modules/db-driver/index.js", `
		import net from 'net';
		export default function connect() { return { query: async () => [net ? 1 : 0] }; }
	`)
	writeProjectFile(t, root, "src/lib/queries.ts", `
		import connect from 'db-driver';
		const db = connect();
		export async function loadUser() { return (await db.query())[0]; }
	`)
	writeProjectFile(t, root, "src/pages/_layout.tsx", `
		import { CacheConfig } from 'cache-config';
		import { loadUser } from '../lib/queries';
		export default function Layout({ children }) {
			return <CacheConfig value={{ fallback: { '/api/user': loadUser() } }}>{children}</CacheConfig>;
		}
	`)
	writeProjectFile(t, root, "src/pages/index.tsx", `export default function Home() { return <h1>Home content</h1>; }`)
	out, err := captureBuild(New(root, cfg))
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if !strings.Contains(out, "`loadUser` from \"../lib/queries\"") || strings.Contains(out, "does not render {children}") {
		t.Errorf("want a warning naming loadUser and no dropped-children warning:\n%s", out)
	}
	html := readBuilt(t, filepath.Join(cfg.OutDir, "index.html"))
	if !strings.Contains(html, "<h1>Home content</h1>") {
		t.Fatalf("the page content was dropped:\n%s", html)
	}
}

func TestLayoutChildrenHolder(t *testing.T) {
	for src, want := range map[string]string{
		`import { P } from "p"; export default function L({ children }) { return <div><P value={1}>{children}</P></div>; }`: "P",
		`export default function L({ children }) { return <main>{children}</main>; }`:                                       "",
		`export default function L() { return <main />; }`:                                                                  "",
	} {
		if got := layoutChildrenHolder(src); got != want {
			t.Errorf("layoutChildrenHolder(%q) = %q, want %q", src, got, want)
		}
	}
}

// TestVendorErrorNamesImportChain: a package client code cannot bundle is
// reported with the chain of imports that brought it in.
func TestVendorErrorNamesImportChain(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	writeProjectFile(t, root, "node_modules/db-driver/package.json", `{"name":"db-driver","version":"1.0.0","main":"index.js"}`)
	writeProjectFile(t, root, "node_modules/db-driver/index.js", `
		import net from 'net';
		export default function connect() { return { ping: () => String(net) }; }
	`)
	writeProjectFile(t, root, "src/lib/queries.ts", `
		import connect from 'db-driver';
		export function ping() { return connect().ping(); }
	`)
	writeProjectFile(t, root, "src/pages/index.tsx", `
		import { useState } from 'react';
		import { ping } from '../lib/queries';
		export default function Home() {
			const [v, setV] = useState('');
			return <button onClick={() => setV(ping())}>{v}</button>;
		}
	`)
	out, err := captureBuild(New(root, cfg))
	if err == nil {
		t.Fatalf("want a build error:\n%s", out)
	}
	if !strings.Contains(out+err.Error(), "imported through src/pages/index.tsx > src/lib/queries.ts > db-driver") {
		t.Fatalf("the error must name the import chain:\n%s\n%v", out, err)
	}
}
