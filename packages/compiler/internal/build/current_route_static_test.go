package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// A Pages Router style helper reads the route through krateCurrentRoute(), the
// way the one krate migrate writes does. A prerendered page folds the read to
// its own path, as it does for usePathname(), so a meta tag built from
// router.asPath has its content in the static HTML.
func TestCurrentRouteFoldsInPrerenderedHead(t *testing.T) {
	t.Parallel()
	e2eEnv(t)
	files := map[string]string{
		"src/lib/router.ts": `import { usePathname, krateCurrentRoute } from '@krate/runtime';
const router = {
  get asPath() { const r = krateCurrentRoute(); return r.pathname + (r.search ? '?' + r.search : ''); },
  get route() { return krateCurrentRoute().pathname; },
};
export function useRouter() { usePathname(); return router; }
`,
		"src/ui/Shell.tsx": `'use client';
import { useRouter } from '../lib/router';
export default function Shell({ children }: { children: any }) {
  const router = useRouter();
  const url = 'https://site.test' + router.asPath;
  return <div><Head><title>t</title><meta property="og:url" content={url} /></Head>{children}</div>;
}
`,
		"src/pages/index.tsx": `import Shell from '../ui/Shell';
export default function Home() { return <Shell><h1>home</h1></Shell>; }
`,
		"src/pages/about.tsx": `import Shell from '../ui/Shell';
export default function About() { return <Shell><h1>about</h1></Shell>; }
`,
	}
	b, root := scProject(t, files)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	for page, want := range map[string]string{"index.html": "https://site.test/", "about/index.html": "https://site.test/about"} {
		html := readBuilt(t, filepath.Join(b.Cfg.OutDir, filepath.FromSlash(page)))
		if !strings.Contains(html, `property=og:url content="`+want+`"`) && !strings.Contains(html, `property=og:url content=`+want+` `) {
			t.Errorf("%s: og:url has no content %q in the static HTML:\n%s", page, want, html)
		}
	}
}
