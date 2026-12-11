package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// TestPnpmPathAliasPackageResolvesOwnDependency covers a package reached
// through a tsconfig paths entry into a pnpm-style symlinked node_modules: its
// own dependency lives next to the real directory only.
func TestPnpmPathAliasPackageResolvesOwnDependency(t *testing.T) {
	t.Parallel()
	store := "node_modules/.pnpm/widgets@1/node_modules/"
	b, root := scProject(t, map[string]string{
		"tsconfig.json":                    `{"compilerOptions":{"baseUrl":".","paths":{"widgets/*":["node_modules/widgets/*"]}}}`,
		store + "widgets/package.json":     `{"name":"widgets","version":"1.0.0","type":"module","exports":{"./*":"./*","./search/*":"./search/*"}}`,
		store + "widgets/search/Button.js": "\"use client\"\nimport { label } from 'sibling-dep';\nimport { h } from 'preact';\nvar Button = (props) => h('button', props, label);\nexport { Button };\n",
		store + "sibling-dep/package.json": `{"name":"sibling-dep","version":"1.0.0","main":"index.js"}`,
		store + "sibling-dep/index.js":     `export const label = "sibling";`,
		"src/pages/index.tsx": `import { Button } from "widgets/search/Button";
export default async function Page() { return <main><Button aria-label="Search">s</Button></main>; }`,
	})
	b.Cfg.LoadTSConfigPaths(root)
	withPreact(t, root)
	if err := os.Symlink(filepath.Join(root, filepath.FromSlash(store), "widgets"), filepath.Join(root, "node_modules", "widgets")); err != nil {
		t.Skipf("cannot symlink: %v", err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
}

// A sync page that builds code with new Function cannot be rendered at build
// time; the diagnostic points at the async page that renders per request.
func TestNewFunctionInSyncPageHintsAsync(t *testing.T) {
	t.Parallel()
	err := buildErr(t, map[string]string{
		"src/pages/index.tsx": `const make = (code: string) => new Function("return " + code)();
function Widget({ code }: { code: string }) {
  const value = make(code);
  return <p>{value}</p>;
}
export default function Page() { return <main><Widget code="1 + 1" /></main>; }`,
	})
	if err == nil {
		t.Fatal("expected a build error")
	}
	for _, want := range []string{"new Function(...)", "async server component"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("error is missing %q: %v", want, err)
		}
	}
}
