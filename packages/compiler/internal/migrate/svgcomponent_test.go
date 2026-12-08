package migrate

import (
	"strings"
	"testing"
)

// An SVG default import is the file URL in Krate. Next.js apps with SVGR
// render it as a component; that only fails in the build, so migrate lists it.
func TestSVGComponentImportIsManual(t *testing.T) {
	root := gapsProject(t, map[string]string{
		"app/page.tsx":          `import Header from "../components/header"; export default function P() { return <Header />; }`,
		"components/header.tsx": `import Logo from "./logo.svg"; export default function H() { return <header><Logo className="h-6" /></header>; }`,
		"components/logo.svg":   `<svg xmlns="http://www.w3.org/2000/svg"/>`,
		"components/badge.tsx":  `import badge from "./badge.svg"; export default function B() { return <img src={badge} alt="" />; }`,
		"components/badge.svg":  `<svg xmlns="http://www.w3.org/2000/svg"/>`,
	})
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, m := range rep.Manual {
		if m.Source == "components/header.tsx" && hasAll(m.Reason, "Logo", "logo.svg", "component") && hasAll(m.Hint, "<img", "SVG markup") {
			found = true
		}
		if m.Source == "components/badge.tsx" {
			t.Errorf("an SVG used as a URL needs no item: %+v", m)
		}
	}
	if !found {
		t.Fatalf("no manual item for the SVG component import: %+v", rep.Manual)
	}
}

func hasAll(s string, parts ...string) bool {
	for _, p := range parts {
		if !strings.Contains(s, p) {
			return false
		}
	}
	return true
}
