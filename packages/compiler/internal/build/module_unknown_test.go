package build

import (
	"strings"
	"testing"
)

// TestUnknownModuleConstantNamesItsCause: a module object the build cannot
// compute is reported with the field and construct that stop it, not as an
// unresolved name.
func TestUnknownModuleConstantNamesItsCause(t *testing.T) {
	t.Parallel()
	b, _ := scProject(t, map[string]string{
		"src/data/meta.ts": `const meta = { title: 'Site', repo: 'https://example.com', handle: new WeakRef({}) };
export default meta;`,
		"src/components/badge.tsx": `export default function Badge({ href }: { href?: string }) {
  if (!href) return null;
  return <a href={href}>repo</a>;
}`,
		"src/pages/index.tsx": `import meta from '../data/meta';
import Badge from '../components/badge';
export default function Home() { return <main><Badge href={meta.repo} /></main>; }`,
	})
	logs := builderStderr(b)
	err := b.BuildAll()
	if err == nil {
		t.Fatal("want a build error")
	}
	out := logs()
	if !strings.Contains(out, "KR8352") || !strings.Contains(out, "module constant meta is not known at build time: handle:") || strings.Contains(out, "unresolved identifier meta") {
		t.Errorf("KR8352 should name the cause:\n%s", out)
	}
}
