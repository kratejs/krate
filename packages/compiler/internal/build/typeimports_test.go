package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// A named import used only as a type is erased, as tsc and esbuild do, so the
// build does not look for a runtime export of that name.
func TestTypeOnlyNamedImportsBuild(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		// A runtime package whose server entry has no Metadata value export.
		"node_modules/@krate/runtime/package.json": `{"name":"@krate/runtime","type":"module","exports":{".":"./index.js","./server":"./server.js"}}`,
		"node_modules/@krate/runtime/index.js":     "export const createSignal = (v) => [() => v, () => {}];\n",
		"node_modules/@krate/runtime/server.js":    "export function resolveMetadata(m) { return m; }\n",
		"src/lib/shapes.ts": `export interface Row { title: string }
export const rows: Row[] = [{ title: "Widget" }];
`,
		"src/pages/_layout.tsx": `import { Metadata } from "@krate/runtime/server";
export const metadata: Metadata = { title: "Shell" };
export default function Layout({ children }: { children: any }) { return <div id="shell">{children}</div>; }
`,
		"src/pages/index.tsx": `import { Metadata } from "@krate/runtime/server";
import { Row, rows } from "../lib/shapes";
export const metadata: Metadata = { title: "Rows" };
const first: Row = rows[0];
export default function Page() { return <h1>{first.title}</h1>; }
`,
	}
	b, root := scProject(t, files)
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	html := builtPageHTML(t, filepath.Join(root, "dist"), "")
	for _, want := range []string{"<h1>Widget</h1>", `id=shell`} {
		if !strings.Contains(html, want) {
			t.Errorf("page HTML lacks %q:\n%s", want, html)
		}
	}
}
