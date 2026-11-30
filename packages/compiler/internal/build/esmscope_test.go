package build

import (
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
)

// TestGeneratedNodeESMHasModuleScope builds a project whose package.json has
// no "type", with middleware and a Node-only API route. Node must load the
// generated .krate/middleware.js and api-node bundle as ES modules without
// the MODULE_TYPELESS_PACKAGE_JSON warning.
func TestGeneratedNodeESMHasModuleScope(t *testing.T) {
	b, root := scProject(t, map[string]string{
		"package.json":        `{ "name": "widget-app", "private": true }`,
		"src/pages/index.tsx": `export default function Home() { return <main>home</main>; }`,
		"src/api/rows.ts": `import { readFileSync } from "node:fs";
export async function GET() { return Response.json({ n: readFileSync("package.json", "utf8").length }); }`,
		"middleware.ts": `export function middleware(request: Request) {
  return new Response(null, { headers: { "x-middleware-next": "1" } });
}`,
	})
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	mw := filepath.Join(root, ".krate", "middleware.js")
	route := filepath.Join(apiNodeBundleDir(b.Cfg.OutDir), "rows.js")
	for _, dir := range []string{filepath.Join(root, ".krate"), ServerOutPath(b.Cfg.OutDir)} {
		data, err := os.ReadFile(filepath.Join(dir, "package.json"))
		if err != nil || string(data) != esmScopePackageJSON {
			t.Fatalf("%s/package.json = %q, %v; want %q", dir, data, err, esmScopePackageJSON)
		}
	}
	if _, err := exec.LookPath("node"); err != nil {
		requireE2E(t, "node is not installed")
		t.Skip("node is not installed")
	}
	var imports []string
	for _, p := range []string{mw, route} {
		if _, err := os.Stat(p); err != nil {
			t.Fatalf("missing bundle: %v", err)
		}
		u := url.URL{Scheme: "file", Path: filepath.ToSlash(p)}
		if !strings.HasPrefix(u.Path, "/") {
			u.Path = "/" + u.Path
		}
		imports = append(imports, "await import("+strconv.Quote(u.String())+");")
	}
	cmd := exec.Command("node", "--input-type=module", "-e", strings.Join(imports, "\n"))
	cmd.Dir = root
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("node failed to import the bundles: %v\n%s", err, out)
	}
	if strings.Contains(string(out), "MODULE_TYPELESS_PACKAGE_JSON") {
		t.Fatalf("node warned about the module type:\n%s", out)
	}
}
