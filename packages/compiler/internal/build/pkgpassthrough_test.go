package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// TestPackageUtilitiesStayServerCode: a server tree imports functions from a
// React-bound package that has no "use client" (pliny's sortPosts, next-intl's
// getTranslations). Only the package's components become client references;
// the functions are the package's own, so calling them on the server works.
func TestPackageUtilitiesStayServerCode(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"node_modules/row-kit/package.json": `{"name":"row-kit","version":"1.0.0","type":"module","main":"index.js","exports":{".":"./index.js","./utils":"./utils.js"},"peerDependencies":{"react":"*"}}`,
		"node_modules/row-kit/index.js": `import { jsx } from "react/jsx-runtime";
export function Badge(props) { return jsx("span", { className: "badge", children: props.label }); }
export { sortRows } from "./utils.js";`,
		"node_modules/row-kit/utils.js": `export function sortRows(rows) { return rows.slice().sort((a, b) => a - b); }
export const rowLimit = 2;`,
		"src/pages/index.tsx": `import { sortRows, rowLimit } from "row-kit/utils";
import { Badge } from "row-kit";

export default async function Home() {
  const rows = sortRows(await Promise.resolve([3, 1, 2]));
  return <main><p id="rows">{rows.slice(0, rowLimit).join(",")}</p><Badge label="hi" /></main>;
}`,
		"src/pages/mixed.tsx": `import { Badge, sortRows } from "row-kit";

export default async function Mixed() {
  const rows = sortRows(await Promise.resolve([2, 1]));
  return <main><p id="rows">{rows.join(",")}</p><Badge label="mixed" /></main>;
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
	stub, _ := os.ReadFile(filepath.Join(root, "dist", ".krate", "server-bundles", "index.server.mjs"))
	if strings.Contains(string(stub), `"sortRows"`) {
		t.Errorf("sortRows was wrapped as a client reference:\n%s", stub)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	status, _, html := getBody(t, base+"/")
	if status != 200 {
		t.Fatalf("status %d:\n%s", status, html)
	}
	for _, want := range []string{`<p id="rows">1,2</p>`, `<span class="badge">hi</span>`} {
		if !strings.Contains(html, want) {
			t.Errorf("response is missing %q:\n%s", want, html)
		}
	}
	// One specifier holds both: the stub wraps Badge and re-exports sortRows.
	status, _, html = getBody(t, base+"/mixed/")
	if status != 200 || !strings.Contains(html, `<p id="rows">1,2</p>`) || !strings.Contains(html, `<span class="badge">mixed</span>`) {
		t.Errorf("mixed: status %d:\n%s", status, html)
	}
}

// TestPackageBoundaryStubPassthrough: the stub of a package specifier wraps
// the components and re-exports the other names from the package.
func TestPackageBoundaryStubPassthrough(t *testing.T) {
	cb := ClientBoundary{ModuleID: "c1", SourcePath: "c1", Spec: "row-kit", Exports: []string{"Badge"}, Passthrough: []string{"sortRows"}}
	var sb strings.Builder
	writeClientBoundaryExports(&sb, cb, "./c1.ssr.mjs", "0", map[string]bool{})
	out := sb.String()
	if !strings.Contains(out, `export const Badge = __krateCB(`) || !strings.Contains(out, `, false, "row-kit")`) || !strings.Contains(out, `export { sortRows } from "./c1.ssr.mjs";`) || !strings.Contains(clientSSRSource(cb), `export { sortRows } from "row-kit";`) {
		t.Fatalf("stub:\n%s", out)
	}
	u := newBoundaryExports()
	u.add(cb)
	got := u.boundaries()
	if len(got) != 1 || strings.Join(got[0].Exports, ",") != "Badge" || strings.Join(got[0].Passthrough, ",") != "sortRows" {
		t.Fatalf("linked boundaries: %+v", got)
	}
}
