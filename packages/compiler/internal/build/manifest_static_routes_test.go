package build

import (
	"os"
	"path/filepath"
	"slices"
	"testing"
)

func TestStaticOnlyRoutesStableAcrossBuilds(t *testing.T) {
	t.Parallel()
	const page = itemGSP + `export default function Item() { return <main>Item</main>; }`
	b, root := scProject(t, map[string]string{
		"src/pages/shop/[item].tsx": page,
		"src/pages/blog/[item].tsx": page,
	})
	build := func(want ...string) {
		t.Helper()
		if err := b.BuildAll(); err != nil {
			t.Fatal(err)
		}
		if got := readManifest(t, root).StaticOnlyRoutes; !slices.Equal(got, want) {
			t.Errorf("static-only routes = %v, want %v", got, want)
		}
	}
	build("/blog/[item]", "/shop/[item]")
	build("/blog/[item]", "/shop/[item]")
	if err := os.Remove(filepath.Join(root, "src", "pages", "shop", "[item].tsx")); err != nil {
		t.Fatal(err)
	}
	build("/blog/[item]")
}
