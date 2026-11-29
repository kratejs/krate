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
