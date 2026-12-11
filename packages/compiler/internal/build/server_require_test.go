package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// A top-level require() of a package or a built-in in a module an async page
// imports runs on Node: page server bundles keep packages external, so
// esbuild's __require shim needs a real require.
func TestServerPageRequireAtModuleTop(t *testing.T) {
	t.Parallel()
	_, cfg := externalsProject(t, map[string]string{
		"node_modules/fake-duration/package.json": `{"name":"fake-duration","version":"1.0.0","main":"index.js"}`,
		"node_modules/fake-duration/index.js":     `module.exports = function (s) { return s === "1h" ? 3600000 : 0; };`,
		"src/lib/rows.ts": `const duration = require("fake-duration");
const path = require("path");
export async function loadRows() { return [{ slug: "a", ttl: duration("1h"), file: path.basename("/x/y.txt") }]; }`,
		"src/pages/[slug].tsx": `import { loadRows } from "../lib/rows";
export async function generateStaticParams() { return (await loadRows()).map((r) => ({ slug: r.slug })); }
export default async function Row({ params }: any) {
  const row = (await loadRows()).find((r) => r.slug === params.slug);
  return <h1 id="row">{row?.ttl}-{row?.file}</h1>;
}`,
	}, nil)
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "a", "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(data), "3600000-y.txt") {
		t.Errorf("prerendered page lacks the required values:\n%s", data)
	}
}
