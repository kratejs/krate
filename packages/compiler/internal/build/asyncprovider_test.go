package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// TestAsyncPageSeesLayoutProvider: a synchronous layout wraps {children} in a
// provider of a package (next-themes, next-intl), and an async page renders a
// client component that reads its context. The layout renders per request
// with the page, so the client component sees the provider on the server.
// The package imports createContext under another name, as use-intl does.
func TestAsyncPageSeesLayoutProvider(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"node_modules/theme-ctx/package.json": `{"name":"theme-ctx","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*"}}`,
		"node_modules/theme-ctx/index.js": `import { createContext as c, useContext as u, createElement as h } from "react";
const Ctx = c([]);
export function ThemeProvider({ themes, children }) { return h(Ctx.Provider, { value: themes }, children); }
export function useThemes() { return u(Ctx); }`,
		"src/components/Themes.tsx": `"use client";
import { useState } from "react";
import { useThemes } from "theme-ctx";
export function Themes() {
  const themes = useThemes();
  const [n, setN] = useState(0);
  return <p id="themes" onClick={() => setN(n + 1)}>themes:{themes.length} clicks:{n}</p>;
}`,
		"src/pages/_layout.tsx": `import { ThemeProvider } from "theme-ctx";
export default function Layout({ children }) {
  return <ThemeProvider themes={["light", "dark", "system"]}>{children}</ThemeProvider>;
}`,
		"src/pages/index.tsx": `import { Themes } from "../components/Themes";
export default async function Page() {
  await Promise.resolve();
  return <main><Themes /></main>;
}`,
		// A "use client" Providers module of the project, the usual Next.js shape.
		"src/components/Providers.tsx": `"use client";
import { ThemeProvider } from "theme-ctx";
export function Providers({ children }) { return <ThemeProvider themes={["one", "two"]}>{children}</ThemeProvider>; }`,
		"src/pages/p/_layout.tsx": `import { Providers } from "../../components/Providers";
export default function Layout({ children }) { return <Providers>{children}</Providers>; }`,
		"src/pages/p/index.tsx": `import { Themes } from "../../components/Themes";
export default async function Page() {
  await Promise.resolve();
  return <main><Themes /></main>;
}`,
	})
	withPreact(t, root)
	e2eEnv(t)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	status, _, html := getBody(t, base+"/")
	if status != 200 || !strings.Contains(html, "themes:3") {
		t.Fatalf("the client component of the async page must see the layout's provider (status %d):\n%s", status, html)
	}
	status, _, html = getBody(t, base+"/p/")
	if status != 200 || !strings.Contains(html, "themes:2") {
		t.Fatalf("the client component must see the provider of the layout's Providers module (status %d):\n%s", status, html)
	}
}

// TestAsyncPageLayoutProviderWithPromiseProps: a synchronous layout hands a
// provider Promises it does not await (SWRConfig's fallback, as the Next.js
// SaaS starter does). Under an async page the provider is a client boundary
// rendered per request; its Promise props are awaited and arrive settled, as
// React Server Components send them, instead of failing every request with
// "is an instance of Promise". A client component reads the value through the
// status fields, the way SWR's use() polyfill does.
func TestAsyncPageLayoutProviderWithPromiseProps(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"node_modules/fake-swr/package.json": `{"name":"fake-swr","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*"}}`,
		"node_modules/fake-swr/index.js": `import { createContext, useContext, createElement as h } from "react";
const Ctx = createContext({ fallback: {} });
export function SWRConfig({ value, children }) { return h(Ctx.Provider, { value }, children); }
export function useSWR(key) {
  const p = useContext(Ctx).fallback[key];
  if (p && typeof p.then === "function") {
    if (p.status === "fulfilled") return { data: p.value };
    throw p;
  }
  return { data: p };
}`,
		"src/lib/rows.ts": `export async function loadUser() { await new Promise((r) => setTimeout(r, 5)); return { name: "Ada" }; }
export async function loadTeam() { return null; }`,
		"src/components/User.tsx": `"use client";
import { useSWR } from "fake-swr";
export function User() {
  const { data } = useSWR("/api/user");
  return <p id="user">user:{data ? data.name : "none"}</p>;
}`,
		"src/pages/_layout.tsx": `import { SWRConfig } from "fake-swr";
import { loadUser, loadTeam } from "../lib/rows";
export default function Layout({ children }) {
  return <SWRConfig value={{ fallback: { "/api/user": loadUser(), "/api/team": loadTeam() } }}>{children}</SWRConfig>;
}`,
		"src/pages/index.tsx": `import { User } from "../components/User";
export default async function Page() {
  await Promise.resolve();
  return <main><User /></main>;
}`,
	})
	withPreact(t, root)
	e2eEnv(t)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	status, _, html := getBody(t, base+"/")
	if status != 200 || !strings.Contains(html, "user:Ada") {
		t.Fatalf("the provider's Promise props must reach the client component settled (status %d):\n%s", status, html)
	}
}
