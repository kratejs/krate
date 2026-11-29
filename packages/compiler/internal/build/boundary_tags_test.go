package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

// boundaryTagFiles render the global <Head> and <Image> tags, and the same
// tags imported from @krate/runtime, inside "use client" components of an
// ISR page, where client components render on Preact.
var boundaryTagFiles = map[string]string{
	"public/dot.svg": `<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"></svg>`,
	"src/components/shell.tsx": `'use client';
import { useState } from 'react';
export default function Shell({ title, children }: { title: string; children?: any }) {
  const [n, setN] = useState(0);
  return (
    <div>
      <Head>
        <title>{title + ' ' + n}</title>
        <meta name="description" content={'about ' + title} />
      </Head>
      <Image src="/dot.svg" width={10} height={10} alt={title} />
      <button id="inc" data-probe="count" onClick={() => setN(n + 1)}>{n}</button>
      {children}
    </div>
  );
}`,
	"src/components/imported.tsx": `'use client';
import { useState } from 'react';
import { Head, Image } from '@krate/runtime';
export default function Imported({ title }: { title: string }) {
  const [n, setN] = useState(0);
  return (
    <div>
      <Head><title>{'imported ' + title}</title></Head>
      <Image src="/dot.svg" width={20} height={20} alt="imported" priority />
      <button id="inc2" data-probe="count2" onClick={() => setN(n + 1)}>{n}</button>
    </div>
  );
}`,
	"src/pages/[slug].tsx": `import Shell from '../components/shell';
export async function generateStaticParams() { return [{ slug: 'alpha' }]; }
export const revalidate = 60;
export default async function Item({ params }: any) {
  return <Shell title={params.slug}><p>body</p></Shell>;
}`,
	"src/pages/imported/[slug].tsx": `import Imported from '../../components/imported';
export async function generateStaticParams() { return [{ slug: 'beta' }]; }
export const revalidate = 60;
export default async function Item({ params }: any) {
  return <Imported title={params.slug} />;
}`,
}

// TestClientBoundaryHeadAndImage builds the ISR pages: the client components
// render their <Head> content into the document head and their <Image> markup
// on the server, and hydrate in the browser.
func TestClientBoundaryHeadAndImage(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, boundaryTagFiles)
	b.Cfg.PublicDir = filepath.Join(root, "public")
	withPreact(t, root)
	e2eEnv(t)
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	html := readDistPage(t, root, "alpha/index.html")
	head, body, _ := strings.Cut(html, "</head>")
	if !strings.Contains(head, "<title>alpha 0</title>") || !regexp.MustCompile(`<meta name="?description"? content="about alpha"`).MatchString(head) {
		t.Errorf("head lacks the client component's <Head> content:\n%s", head)
	}
	if strings.Contains(body, "krate-head") || strings.Contains(body, "<title>") {
		t.Errorf("<Head> content left in the body:\n%s", body)
	}
	if !regexp.MustCompile(`<img [^>]*src="?/dot.svg"?[^>]*alt="?alpha"?`).MatchString(body) {
		t.Errorf("body lacks the <Image> markup:\n%s", body)
	}
	imported := readDistPage(t, root, "imported/beta/index.html")
	if !strings.Contains(imported, "<title>imported beta</title>") || !regexp.MustCompile(`<img [^>]*fetchpriority="?high"?`).MatchString(imported) {
		t.Errorf("imported Head/Image did not render on the server:\n%s", imported)
	}

	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		return
	}
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	res := runProbes(t, browser, base+"/alpha/", "#inc")
	if res.Before["title"] != "alpha 0" || res.After["count"] != "1" || res.After["title"] != "alpha 1" || len(res.Errors) > 0 {
		t.Errorf("alpha: %+v", res)
	}
	res = runProbes(t, browser, base+"/imported/beta/", "#inc2")
	if res.Before["title"] != "imported beta" || res.After["count2"] != "1" || len(res.Errors) > 0 {
		t.Errorf("imported: %+v", res)
	}
}
