package migrate

import (
	"strings"
	"testing"
)

func TestMetadataTypeImportsBecomeImportType(t *testing.T) {
	root := t.TempDir()
	writeNextFile(t, root, "package.json", `{"dependencies":{"next":"16.0.0"}}`)
	writeNextFile(t, root, "app/layout.tsx", `import { Metadata, Viewport } from 'next'
export const metadata: Metadata = { title: 'Hi' }
export const viewport: Viewport = { themeColor: 'black' }
export default function RootLayout({ children }: { children: React.ReactNode }) {
  return <html lang="en"><body>{children}</body></html>
}`)
	writeNextFile(t, root, "app/page.tsx", `import { type Metadata, ResolvingMetadata as RM } from "next";
export async function generateMetadata(_: unknown, parent: RM): Promise<Metadata> { return { title: (await parent).title } }
export default function Page() { return <h1>hi</h1> }`)
	writeNextFile(t, root, "app/sitemap.ts", `import type { MetadataRoute } from "next";
export default function sitemap(): MetadataRoute.Sitemap { return [] }`)
	rep, err := ScanNext(root)
	if err != nil {
		t.Fatal(err)
	}
	want := map[string]string{
		"src/pages/_layout.tsx": `import type { Metadata, Viewport } from '@krate/runtime/server'`,
		"src/pages/index.tsx":   `import type { Metadata, ResolvingMetadata as RM } from "@krate/runtime/server";`,
	}
	for target, line := range want {
		f := findPlan(rep, target)
		if f == nil {
			t.Fatalf("%s not planned", target)
		}
		if !strings.Contains(string(f.Content), line) {
			t.Errorf("%s: want %q in:\n%s", target, line, f.Content)
		}
	}
	for _, f := range rep.Files {
		if strings.HasSuffix(f.Target, "sitemap.ts") && !strings.Contains(string(f.Content), `import type { MetadataRoute } from "@krate/runtime/server";`) {
			t.Errorf("%s: type import not kept as import type:\n%s", f.Target, f.Content)
		}
	}
}
