package build

import (
	"maps"
	"os"
	"path/filepath"
	"testing"
)

// BuildAll recreates the output directory. A hit must restore each asset
// along with the referring HTML and CSS, even for shared layouts.
func TestPageCacheIndirectAssetInputs(t *testing.T) {
	const page = `export default function Page(){return <p>text</p>}`
	const layout = `import "./a.css"; export default function Layout({children}){return <main>{children}</main>}`
	const image = `![Asset](./dot.png)`
	const cssImage = `p {background:url("./dot.png")}`
	for _, tc := range []struct {
		name, ext, page, layout, css, asset, old, next string
	}{
		{"MarkdownImage", "md", image, "", "", "dot.png", "old", "new"},
		{"MarkdownAddImage", "md", image, "", "", "dot.png", "", "new"},
		{"LayoutNestedCSS", "tsx", page, layout, `@import "./other.css";`, "other.css", "p {color:red;}", "p {color:tan;}"},
		{"LayoutImage", "tsx", page, `import picture from "./dot.png"; export default function Layout({children}){return <main><img src={picture}/>{children}</main>}`, "", "dot.png", "old", "new"},
		{"LayoutCSSImage", "tsx", page, layout, cssImage, "dot.png", "old", "new"},
		{"CSSAddImage", "tsx", `import "./a.css"; ` + page, "", cssImage, "dot.png", "", "new"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			files := map[string]string{"src/pages/index." + tc.ext: tc.page}
			if tc.layout != "" {
				files["src/pages/_layout.tsx"] = tc.layout
			}
			if tc.css != "" {
				files["src/pages/a.css"] = tc.css
			}
			if tc.old != "" {
				files["src/pages/"+tc.asset] = tc.old
			}
			b, root := scProject(t, files)
			b.diskCache.enabled = true
			snapshot := func(builder *Builder) map[string]string {
				t.Helper()
				if err := builder.BuildAll(); err != nil {
					t.Fatal(err)
				}
				out := map[string]string{}
				dir := builder.Cfg.OutDir
				err := filepath.WalkDir(dir, func(path string, d os.DirEntry, err error) error {
					if err != nil || d.IsDir() {
						return err
					}
					switch filepath.Ext(path) {
					case ".html", ".css", ".png":
						data, err := os.ReadFile(path)
						if err != nil {
							return err
						}
						out[path] = string(data)
					}
					return nil
				})
				if err != nil {
					t.Fatal(err)
				}
				return out
			}
			before := snapshot(b)
			writeFileRel(t, root, "src/pages/"+tc.asset, tc.next)
			after := snapshot(b)
			fresh := New(root, b.Cfg)
			fresh.diskCache.enabled = false
			if cold := snapshot(fresh); !maps.Equal(cold, after) || maps.Equal(before, cold) {
				t.Fatal("changed dependency did not match a clean build")
			}
			replay := New(root, b.Cfg)
			replay.diskCache.enabled = true
			if got := snapshot(replay); !maps.Equal(got, after) {
				t.Fatal("replayed page did not restore the same HTML, CSS and assets")
			}
			if hits, _ := replay.diskCache.stats(); hits != 1 {
				t.Errorf("expected one page cache hit, got %d", hits)
			}
		})
	}
}
