package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// A component without "use client" reads a query through URLSearchParams, as
// the generated next/router helper's router.query does; the build folds it
// instead of failing with "unsupported expression: new URLSearchParams(...)".
func TestURLSearchParamsInStaticComponent(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"src/lib/query.ts": `export function queryOf(search: string) {
  const query: Record<string, string | string[]> = {};
  new URLSearchParams(search).forEach((v, k) => {
    const prev = query[k];
    query[k] = prev === undefined ? v : Array.isArray(prev) ? [...prev, v] : [prev, v];
  });
  return query;
}
export const link = (q: Record<string, string>) => "/rows?" + new URLSearchParams(q).toString();`,
		"src/components/Widget.tsx": `import { queryOf, link } from "../lib/query";
export default function Widget() {
  const query = queryOf("?ticket=7&tag=a&tag=b");
  return <p id="w" data-tags={String(query.tag)}><a href={link({ page: "2", q: "a b" })}>{query.ticket}</a></p>;
}`,
		"src/pages/index.tsx": `import Widget from "../components/Widget";
export default function Page() { return <main><Widget /></main>; }`,
	})
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	html := builtPageHTML(t, filepath.Join(root, "dist"), "")
	for _, want := range []string{`data-tags=a,b`, `href="/rows?page=2&amp;q=a+b"`, `>7</a>`} {
		if !strings.Contains(html, want) {
			t.Errorf("page HTML lacks %q:\n%s", want, html)
		}
	}
}
