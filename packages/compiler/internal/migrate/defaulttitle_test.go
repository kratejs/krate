package migrate

import "testing"

// A page whose head is empty gets Krate's generic title where Next.js emitted
// none. A root layout without a title is the usual cause, so migrate says so.
func TestMigrateNotesTheDefaultTitle(t *testing.T) {
	rep, err := ScanNext(gapsProject(t, map[string]string{
		"app/layout.tsx": `export default function L({ children }: { children: React.ReactNode }) { return <html><body>{children}</body></html>; }`,
		"app/page.tsx":   `export default function P() { return <main/>; }`,
	}))
	if err != nil {
		t.Fatal(err)
	}
	if !hasInfo(rep, "Krate App") {
		t.Errorf("a root layout without a title is not noted: %v", rep.Info)
	}
	for name, layout := range map[string]string{
		"metadata title": `export const metadata = { title: "Shop" }; export default function L({ children }: { children: React.ReactNode }) { return <html><body>{children}</body></html>; }`,
		"title template": `export const metadata = { title: { default: "Shop", template: "%s | Shop" } }; export default function L({ children }: { children: React.ReactNode }) { return <html><body>{children}</body></html>; }`,
	} {
		rep, err := ScanNext(gapsProject(t, map[string]string{"app/layout.tsx": layout, "app/page.tsx": `export default function P() { return <main/>; }`}))
		if err != nil {
			t.Fatal(err)
		}
		if hasInfo(rep, "Krate App") {
			t.Errorf("%s: the app sets a title, nothing to note: %v", name, rep.Info)
		}
	}
}
