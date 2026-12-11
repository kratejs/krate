package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/evanw/esbuild/pkg/api"
)

// TestIslandJSXSourceLocations compiles a project module the way an island
// bundle does: with dev source locations its elements carry data-krate-src,
// a dependency's do not, and without them nothing changes.
func TestIslandJSXSourceLocations(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeProject(t, root, map[string]string{
		"src/islands/Chart.tsx":          "import { Dot } from 'dots';\nexport function Chart({ n }: { n: number }) {\n  return <figure class=\"chart\">{[n].map((v) => <Dot v={v} />)}<figcaption>c</figcaption></figure>;\n}\n",
		"node_modules/dots/package.json": `{"name":"dots","version":"1.0.0","main":"index.jsx"}`,
		"node_modules/dots/index.jsx":    "export const Dot = ({ v }) => <i class=\"dot\">{v}</i>;\n",
	})
	entry := filepath.Join(root, "src", "islands", "Chart.tsx")
	build := func(srcRoot string) string {
		res := api.Build(api.BuildOptions{
			EntryPoints: []string{entry},
			Bundle:      true,
			Write:       false,
			Format:      api.FormatESModule,
			External:    []string{"preact", "preact/*"},
			Plugins:     []api.Plugin{islandJSXPluginFor("preact", srcRoot, "", srcRoot)},
			LogLevel:    api.LogLevelSilent,
		})
		if len(res.Errors) > 0 || len(res.OutputFiles) == 0 {
			t.Fatalf("build: %v", res.Errors)
		}
		return string(res.OutputFiles[0].Contents)
	}
	out := build(root)
	for _, want := range []string{`"data-krate-src": "src/islands/Chart.tsx:3:10"`, `"data-krate-src": "src/islands/Chart.tsx:3:63"`} {
		if !strings.Contains(out, want) {
			t.Errorf("missing %s in\n%s", want, out)
		}
	}
	if strings.Count(out, "data-krate-src") != 2 {
		t.Errorf("a dependency or a component was marked:\n%s", out)
	}
	if plain := build(""); strings.Contains(plain, "data-krate") {
		t.Errorf("source locations without the option:\n%s", plain)
	}
	if _, err := os.Stat(entry); err != nil {
		t.Fatal(err)
	}
}
