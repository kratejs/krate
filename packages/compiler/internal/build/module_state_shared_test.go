package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// moduleStateFiles has two hydrated components that call a helper of one
// module, which keeps a counter at its top level, and a pure helper.
var moduleStateFiles = map[string]string{
	"src/lib/counter.ts": `var count = 0;
const STEP = 1;
function next() { count += STEP; return count; }
export function bump() { return next(); }
export function label(n: number) { return 'clicks: ' + n; }
`,
	"src/components/first.tsx": `import { createSignal } from '@krate/runtime';
import { bump, label } from '../lib/counter';
export default function First() {
  const [n, setN] = createSignal(0);
  return <button id="first" data-probe="first" onClick={() => setN(bump())}>{label(n())}</button>;
}
`,
	"src/components/second.tsx": `import { createSignal } from '@krate/runtime';
import { bump, label } from '../lib/counter';
export default function Second() {
  const [n, setN] = createSignal(0);
  return <button id="second" data-probe="second" onClick={() => setN(bump() * 10)}>{label(n())}</button>;
}
`,
	"src/pages/index.tsx": `import First from '../components/first';
import Second from '../components/second';
export default function Page() { return <main><First /><Second /></main>; }
`,
}

// A module imported by two hydrated components is one module on the page:
// its state and the helpers that read it are declared once in the page
// script, not once inside each component's scope.
func TestModuleStateSharedByComponents(t *testing.T) {
	t.Parallel()
	site := buildSharedSite(t, t.TempDir(), moduleStateFiles, false)
	js := site.pageJS(t, "index.html")
	for _, once := range []string{"var count=", "count += STEP", "function bump(", "function next(", "var STEP="} {
		if n := strings.Count(js, once); n != 1 {
			t.Errorf("page script holds %q %d times, want once:\n%s", once, n, js)
		}
	}
	// The helpers precede the component scopes, outside of them.
	if i, j := strings.Index(js, "function bump("), strings.Index(js, "// component"); i < 0 || j < 0 || i > j {
		t.Errorf("bump should be declared ahead of the component scopes:\n%s", js)
	}
}

// TestBrowserModuleStateSharedByComponents clicks both components: the
// second sees the count the first left.
func TestBrowserModuleStateSharedByComponents(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	b, root := scProject(t, moduleStateFiles)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	res := runProbes(t, browser, base+"/", "#first", "#second", "#first")
	if res.Before["first"] != "clicks: 0" || res.After["first"] != "clicks: 3" || res.After["second"] != "clicks: 20" || len(res.Errors) > 0 {
		t.Errorf("components should share the module's count: %+v", res)
	}
}
