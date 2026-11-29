package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const islandSVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1"/></svg>`

// An asset import inside a client component is its hashed URL, as in a page,
// and the build copies the file.
func TestIslandAssetImportIsHashedURL(t *testing.T) {
	t.Parallel()
	for _, page := range []string{
		"export default function Home() { return <main><Brand /></main>; }",
		"export default async function Home() { return <main><Brand /></main>; }",
	} {
		b, root := scProject(t, map[string]string{
			"src/components/logo.svg": islandSVG,
			"src/components/Brand.tsx": `"use client";
import { useState } from "react";
import logo from "./logo.svg";
export default function Brand() {
  const [n, setN] = useState(0);
  return <button onClick={() => setN(n + 1)}><img src={logo} alt="" />{n}</button>;
}`,
			"src/pages/index.tsx": `import Brand from "../components/Brand";
` + page,
		})
		withPreact(t, root)
		if err := b.BuildAll(); err != nil {
			t.Fatalf("BuildAll (%s): %v", page, err)
		}
		assets, _ := filepath.Glob(filepath.Join(root, "dist", "assets", "logo-*.svg"))
		if len(assets) != 1 {
			t.Fatalf("logo not copied to dist/assets (%s): %v", page, assets)
		}
		url := "/assets/" + filepath.Base(assets[0])
		found := false
		_ = filepath.WalkDir(filepath.Join(root, "dist"), func(p string, d os.DirEntry, err error) error {
			if err == nil && !d.IsDir() && (strings.HasSuffix(p, ".js") || strings.HasSuffix(p, ".html")) {
				if data, _ := os.ReadFile(p); strings.Contains(string(data), url) {
					found = true
				}
			}
			return nil
		})
		if !found {
			t.Errorf("no output references %s (%s)", url, page)
		}
	}
}

// SVGR-style use (<Logo />) gets a Krate explanation, not esbuild's missing
// loader error.
func TestIslandSVGAsComponentIsExplained(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"src/components/logo.svg": islandSVG,
		"src/components/Brand.tsx": `"use client";
import { useState } from "react";
import Logo from "./logo.svg";
export default function Brand() {
  const [n, setN] = useState(0);
  return <button onClick={() => setN(n + 1)}><Logo />{n}</button>;
}`,
		"src/pages/index.tsx": "import Brand from \"../components/Brand\";\nexport default async function Home() { return <main><Brand /></main>; }",
	})
	withPreact(t, root)
	err := b.BuildAll()
	if err == nil {
		t.Fatal("rendering an SVG URL as a component must fail")
	}
	if !strings.Contains(err.Error(), "rendered as a component") || !strings.Contains(err.Error(), "<img src={Logo}") {
		t.Errorf("missing the SVG explanation: %v", err)
	}
	if strings.Contains(err.Error(), "No loader is configured") {
		t.Errorf("raw esbuild error leaked: %v", err)
	}
}
