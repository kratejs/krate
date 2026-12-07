package build

import (
	"path/filepath"
	"strings"
	"testing"
)

func TestInjectIslandTagsAliasesWhenNameIsAlsoAValue(t *testing.T) {
	src := "export default function P() { const i = new Image(); return <p><Image src=\"/a.png\" /><Link href=\"/x\">x</Link></p>; }"
	got := injectIslandTags(src)
	if !strings.Contains(got, "Image as __krateTag_Image") {
		t.Errorf("Image is not imported under an alias:\n%s", got)
	}
	if !strings.Contains(got, "<__krateTag_Image src") || strings.Contains(got, "<Image") {
		t.Errorf("the JSX tag is not rewritten:\n%s", got)
	}
	if !strings.Contains(got, "new Image()") {
		t.Errorf("the constructor call changed:\n%s", got)
	}
	if !strings.Contains(got, "import { Link, Image as __krateTag_Image }") || !strings.Contains(got, "<Link href") || !strings.Contains(got, "</Link>") {
		t.Errorf("Link, used only as a tag, keeps its name:\n%s", got)
	}
}

func TestInjectIslandTagsKeepsNameWhenOnlyTags(t *testing.T) {
	src := "export default () => <Image src=\"/a.png\" alt={window.Image ? 'x' : 'y'} />;"
	got := injectIslandTags(src)
	if !strings.HasPrefix(got, "import { Image } from") || !strings.Contains(got, "<Image src") {
		t.Errorf("a module that uses Image only as a tag changed:\n%s", got)
	}
}

func TestInjectServerGlobalsAliasesWhenNameIsAlsoAValue(t *testing.T) {
	src := "export default () => { const i = new Image(); return <Image src=\"/a.png\" />; };"
	got := injectServerGlobals(src)
	if !strings.HasPrefix(got, "import { Image as __krateTag_Image } from '@krate/runtime/server';\n") || !strings.Contains(got, "new Image()") || !strings.Contains(got, "<__krateTag_Image src") {
		t.Errorf("server globals shadow the Image constructor:\n%s", got)
	}
	if twice := injectServerGlobals(got); twice != got {
		t.Errorf("injecting twice changes the module:\n%s", twice)
	}
}

// A CommonJS dependency of an external island that requires "react" (as
// use-sync-external-store/shim does for Radix's hydration check) gets the
// getServerSnapshot-aware server React while the build prerenders the island,
// so a browser-only branch behind the server snapshot is not taken and the
// island keeps its server HTML.
func TestExternalIslandPrerenderUsesServerSnapshotThroughRequire(t *testing.T) {
	t.Parallel()
	e2eEnv(t)
	files := map[string]string{
		"node_modules/fake-shim/package.json": `{"name":"fake-shim","version":"1.0.0","main":"index.js"}`,
		"node_modules/fake-shim/index.js": `var React = require('react');
exports.useSyncExternalStore = React.useSyncExternalStore;
`,
		"src/ui/Hydrated.tsx": `'use client';
import { useSyncExternalStore } from 'fake-shim';
import { HomeIcon } from 'fake-icons';
export default function Hydrated() {
  const hydrated = useSyncExternalStore(() => () => {}, () => true, () => false);
  return <p><HomeIcon />{hydrated ? window.innerWidth + ' wide' : 'server markup'}</p>;
}
`,
		"src/pages/index.tsx": `import Hydrated from '../ui/Hydrated';
export default function Home() { return <main><Hydrated /></main>; }
`,
	}
	for k, v := range reactIconPackage {
		files[k] = v
	}
	b, root := scProject(t, files)
	withPreact(t, root)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	realReactFixture(t, root)
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	if strings.Contains(out, "KR8008") {
		t.Errorf("the island stays client-only:\n%s", out)
	}
	html := readBuilt(t, filepath.Join(b.Cfg.OutDir, "index.html"))
	if !strings.Contains(html, "server markup") {
		t.Errorf("the prerender does not hold the island's server markup:\n%s", html)
	}
}
