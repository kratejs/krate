package migrate

import (
	"strings"
	"testing"
)

func notFoundFiles(rep *Report) []PlannedFile {
	var out []PlannedFile
	for _, f := range rep.Files {
		if f.Kind == KindNotFound || strings.HasPrefix(f.Target, "src/pages/404.") {
			out = append(out, f)
		}
	}
	return out
}

// Next.js answers an unknown URL with an HTML 404 page even when the app has
// no not-found file; Krate would answer plain text. Migrate writes the page.
func TestMigrateAddsDefaultNotFoundPage(t *testing.T) {
	root := gapsProject(t, map[string]string{"app/page.tsx": `export default function P() { return <main/>; }`})
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	files := notFoundFiles(rep)
	if len(files) != 1 || files[0].Target != "src/pages/404.tsx" || files[0].Source != "" {
		t.Fatalf("want one generated src/pages/404.tsx, got %+v", files)
	}
	body := string(files[0].Content)
	for _, want := range []string{"This page could not be found.", "404", "export default function NotFound", "prefers-color-scheme: dark"} {
		if !strings.Contains(body, want) {
			t.Errorf("the page lacks %q:\n%s", want, body)
		}
	}
	if strings.Contains(body, "next") {
		t.Errorf("the page must not import from next:\n%s", body)
	}
}

func TestMigrateKeepsTheAppsOwnNotFoundPage(t *testing.T) {
	for name, files := range map[string]map[string]string{
		"not-found.tsx":  {"app/page.tsx": `export default function P() { return <main/>; }`, "app/not-found.tsx": `export default function N() { return <p>mine</p>; }`},
		"pages 404":      {"pages/index.tsx": `export default function P() { return <main/>; }`, "pages/404.tsx": `export default function N() { return <p>mine</p>; }`},
		"existing krate": {"app/page.tsx": `export default function P() { return <main/>; }`, "src/pages/404.tsx": `export default function N() { return <p>mine</p>; }`},
	} {
		rep, err := ScanNext(gapsProject(t, files))
		if err != nil {
			t.Fatal(err)
		}
		for _, f := range notFoundFiles(rep) {
			if f.Source == "" {
				t.Errorf("%s: a generated page replaced or duplicated the app's own: %+v", name, f)
			}
		}
	}
	// A segment-only not-found page leaves the root without one.
	rep, _ := ScanNext(gapsProject(t, map[string]string{"app/page.tsx": `export default function P() { return <main/>; }`, "app/blog/page.tsx": `export default function B() { return <main/>; }`, "app/blog/not-found.tsx": `export default function N() { return <p>blog</p>; }`}))
	generated := false
	for _, f := range notFoundFiles(rep) {
		generated = generated || f.Source == ""
	}
	if !generated {
		t.Errorf("a segment not-found does not answer the root: %+v", notFoundFiles(rep))
	}
}
