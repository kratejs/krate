package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestPendingHTMLMatchesPublishedDocuments(t *testing.T) {
	for _, assets := range []bool{false, true} {
		var want string
		for _, deferWrites := range []bool{false, true} {
			root := t.TempDir()
			html := "<head>" + buildIDPlaceholder + "</head><script src='/chunks/island_0123456789ab.js'></script><p>island_0123456789ab.json</p>"
			if assets {
				writeFileRel(t, root, "chunks/island_0123456789ab.js", "export default 12")
			}
			page := filepath.Join(root, "docs", "index.html")
			pub := filepath.Join(root, "public", "index.html")
			pending := map[string]string{}
			if deferWrites {
				pending[page] = html
				pending[pub] = "overwritten"
			} else {
				writeFileRel(t, root, "docs/index.html", html)
			}
			writeFileRel(t, root, "public/index.html", "public")
			names, err := nameOutputsWithHTML(root, map[string]bool{"public/index.html": true}, pending)
			if err != nil {
				t.Fatal(err)
			}
			got := readOut(t, root, "docs/index.html")
			if !strings.Contains(got, names.buildID) || strings.Contains(got, buildIDPlaceholder) {
				t.Fatal(got)
			}
			if deferWrites && got != want {
				t.Fatalf("pending HTML differs from disk pass: %q vs %q", got, want)
			}
			want = got
			if data, err := os.ReadFile(pub); err != nil || string(data) != "public" {
				t.Fatal("public collision changed")
			}
		}
	}
}
