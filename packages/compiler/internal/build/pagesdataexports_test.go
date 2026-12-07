package build

import (
	"strings"
	"testing"
)

// A Pages Router data function is never called, so the build names it and the
// replacement instead of rendering the page with undefined props.
func TestPagesDataExportIsReported(t *testing.T) {
	t.Parallel()
	b, _ := scProject(t, map[string]string{
		"src/pages/index.tsx": `export default function Home({ items }: { items?: string[] }) {
  return <ul>{(items ?? []).map((i) => <li>{i}</li>)}</ul>;
}
export async function getStaticProps() { return { props: { items: ["a"] } }; }
`,
		"src/pages/[id].tsx": `export default function Item() { return <p>item</p>; }
export const getStaticPaths = async () => ({ paths: [], fallback: false });
export const getServerSideProps = async () => ({ props: {} });
`,
		"src/pages/plain.tsx": `export default function Plain() { return <p>plain</p>; }
`,
	})
	logs := builderStderr(b)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, logs())
	}
	out := logs()
	for _, want := range []string{"KR8606", "`getStaticProps` is never called", "`getStaticPaths` is never called", "`getServerSideProps` is never called", "generateStaticParams"} {
		if !strings.Contains(out, want) {
			t.Errorf("warnings should contain %q:\n%s", want, out)
		}
	}
	if n := strings.Count(out, "KR8606"); n != 3 {
		t.Errorf("want one KR8606 per export (3), got %d:\n%s", n, out)
	}
}
