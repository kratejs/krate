package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Stop between parsing and disk publication. Even a same-size edit with
// the original timestamp must not make the previous output reusable.
func TestPageCacheChangedBeforePublication(t *testing.T) {
	for _, name := range []string{"index.tsx", "card.tsx", "data.json", "theme.css", "nested.css", "dot.png", "logo.png"} {
		t.Run(name, func(t *testing.T) {
			files := map[string]string{
				"src/pages/index.tsx":  `import {Card} from "./card"; import data from "./data.json"; import "./theme.css"; import logo from "./logo.png"; export default function Home(){return <main><Card/>old</main>}`,
				"src/pages/card.tsx":   `export function Card(){return <p>old</p>}`,
				"src/pages/data.json":  `{"name":"old"}`,
				"src/pages/theme.css":  `@import "./nested.css"; main{color:red}/*old*/`,
				"src/pages/nested.css": `p {background:url("./dot.png")}/*old*/`,
				"src/pages/dot.png":    "old" + strings.Repeat("x", 600000),
				"src/pages/logo.png":   "old",
			}
			b, root := scProject(t, files)
			b.diskCache.enabled = true
			page := filepath.Join(root, "src/pages/index.tsx")
			bundle, err := b.newBundler().Bundle(page)
			if err != nil {
				t.Fatal(err)
			}
			deps := append([]string{}, bundle.CSSDeps...)
			for _, m := range bundle.Modules {
				deps = append(deps, m.Path)
			}
			record := &PageResult{Program: findEntryModule(bundle.Modules).Program, HTML: "old"}
			changed := filepath.Join(filepath.Dir(page), name)
			stat, err := os.Stat(changed)
			if err != nil {
				t.Fatal(err)
			}
			newBytes := strings.Replace(files["src/pages/"+name], "old", "new", 1)
			if err := os.WriteFile(changed, []byte(newBytes), 0644); err != nil {
				t.Fatal(err)
			}
			if err := os.Chtimes(changed, stat.ModTime(), stat.ModTime()); err != nil {
				t.Fatal(err)
			}
			b.maybeStoreDiskPage(page, record, deps, bundle, nil, nil, diskPageExtras{})
			b.diskCache.finishPages()
			if old, _, ok := b.tryDiskReplayFor(page, page, page); ok {
				t.Fatalf("page built from old %s replayed as new: %q", name, old.HTML)
			}
		})
	}
}
