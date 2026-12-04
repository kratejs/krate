package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

const headMetaLayout = `import type { Metadata } from "@krate/runtime/server";
export const metadata: Metadata = {
  metadataBase: new URL("https://example.com"),
  title: "Shell",
  alternates: { canonical: "./" },
  openGraph: { url: "./", title: "Shell" },
  robots: {
    index: true,
    follow: true,
    googleBot: { index: true, follow: true, "max-video-preview": -1, "max-image-preview": "large", "max-snippet": -1 },
  },
};
export default function Shell({ children }: { children: any }) {
  return (
    <>
      <link rel="icon" href="/favicon.ico" />
      <meta name="theme-color" content="#fff" />
      <main>{children}</main>
    </>
  );
}`

// A relative "./" URL resolves against the page's path, the googleBot extras
// survive, and the layout's bare <link>/<meta> reach the head of a request-time
// page as they do on a static one.
func TestMetadataRelativeURLsAndHeadHoistOnRequestTimePage(t *testing.T) {
	t.Parallel()
	b, root := setupPrerenderProject(t, map[string]string{
		"src/pages/_layout.tsx":   headMetaLayout,
		"src/pages/index.tsx":     `export default function Home() { return <h1>home</h1>; }`,
		"src/pages/blog/post.tsx": `export default function Post() { return <h1>post</h1>; }`,
		"src/pages/blog/live.tsx": `export default async function Live() { return <h1>live</h1>; }`,
		"src/pages/docs/[slug].tsx": `export function generateStaticParams() { return [{ slug: "intro" }]; }
export default function Doc() { return <h1>doc</h1>; }`,
	}, false)
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	const bot = `<meta name=googlebot content="index, follow, max-video-preview:-1, max-image-preview:large, max-snippet:-1">`
	for page, path := range map[string]string{"index.html": "/", "blog/post/index.html": "/blog/post", "docs/intro/index.html": "/docs/intro"} {
		html := readDistPage(t, root, page)
		want := "https://example.com" + path
		for _, tag := range []string{"<link rel=canonical href=" + want + ">", "<link rel=canonical href=\"" + want + "\">", "property=og:url content=" + want, "property=og:url content=\"" + want + "\""} {
			if strings.Contains(html, tag) {
				want = ""
				break
			}
		}
		if want != "" {
			t.Errorf("%s: canonical and og:url should resolve to %s:\n%s", page, path, html)
		}
		if strings.Contains(html, "/./") || !strings.Contains(html, bot) {
			t.Errorf("%s: want googlebot extras and no /./:\n%s", page, html)
		}
	}

	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatal(err)
	}
	code, body := getText(t, base+"/blog/live")
	if code != 200 {
		t.Fatalf("/blog/live = %d:\n%s", code, body)
	}
	end := strings.Index(body, "</head>")
	if end < 0 {
		t.Fatalf("no </head>:\n%s", body)
	}
	head := body[:end]
	for _, want := range []string{`rel="icon"`, `name="theme-color"`, "https://example.com/blog/live", bot} {
		if !strings.Contains(head, want) && !strings.Contains(head, strings.ReplaceAll(want, `"`, "")) {
			t.Errorf("/blog/live head lacks %s:\n%s", want, head)
		}
	}
	if strings.Contains(body[end:], "<link rel=\"icon\"") || strings.Contains(head, "/./") {
		t.Errorf("/blog/live: the icon link must leave the body and no /./ may remain:\n%s", body)
	}
}

// A reactive <meta content> whose value comes from a router facade (a module
// singleton with getters over usePathname) has its value in the static HTML.
func TestStaticHeadMetaFromRouterFacade(t *testing.T) {
	t.Parallel()
	b, root := scProject(t, map[string]string{
		"src/lib/router.ts": `import { usePathname } from "@krate/runtime";
const facade = { get asPath() { return String(usePathname()); } };
export function useFacade() { return facade; }`,
		"src/components/seo.tsx": `"use client";
import { useState } from "react";
import { useFacade } from "../lib/router";
export default function Seo() {
  const router = useFacade();
  const [n, setN] = useState(0);
  const url = "https://example.com" + router.asPath;
  return (
    <div>
      <Head>
        <title>Probe</title>
        <meta property="og:url" content={url} />
      </Head>
      <button onClick={() => setN(n + 1)}>{n}</button>
    </div>
  );
}`,
		"src/pages/about/us.tsx": `import Seo from "../../components/seo";
export default function Us() { return <Seo />; }`,
	})
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	if err := b.BuildAll(); err != nil {
		t.Fatalf("BuildAll: %v", err)
	}
	html := readDistPage(t, root, "about/us/index.html")
	if !strings.Contains(html, "content=https://example.com/about/us") {
		t.Errorf("og:url should carry the page URL in the static HTML:\n%s", html)
	}
}

// The client Head leaves the links the server already rendered alone and
// sets a link's attributes before it joins the head.
func TestBrowserClientHeadDoesNotDuplicateLinks(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	ensureRuntimeDist(t)
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	b, root := scProject(t, map[string]string{
		"src/components/seo.tsx": `"use client";
import { useState } from "react";
export default function Seo() {
  const [n, setN] = useState(0);
  return (
    <div>
      <Head>
        <link rel="icon" type="image/png" href="/favicon.ico" />
        <link rel="manifest" href="/site.webmanifest" />
        <link rel="preload" href="/font.woff2" as="font" type="font/woff2" crossOrigin="anonymous" />
      </Head>
      <button id="inc" onClick={() => setN(n + 1)}>{n}</button>
    </div>
  );
}`,
		"src/pages/index.tsx": `import Seo from "../components/seo";
export const revalidate = 60;
export default async function Home() { return <Seo />; }`,
	})
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Fatal(err)
	}
	withPreact(t, root)
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	base, err := startKrateServer(t, root, b.Cfg)
	if err != nil {
		t.Fatal(err)
	}
	script := `const { ` + browser + ` } = require('playwright');
(async () => {
  const b = await ` + browser + `.launch();
  const p = await b.newPage();
  const warnings = [];
  p.on('console', (m) => { if ((m.type() === 'warning' || m.type() === 'error') && !/Failed to load resource/.test(m.text())) warnings.push(m.text()); });
  await p.goto(process.argv[1], { waitUntil: 'networkidle' });
  await p.click('#inc');
  await p.waitForTimeout(300);
  const counts = await p.evaluate(() => {
    const c = {};
    document.head.querySelectorAll('link[rel=icon],link[rel=manifest],link[rel=preload]').forEach((e) => { const k = e.getAttribute('rel'); c[k] = (c[k] || 0) + 1; });
    return c;
  });
  console.log(JSON.stringify({ counts, warnings }));
  await b.close();
})().catch((e) => { console.error(e); process.exit(1); });`
	cmd := exec.Command("node", "-e", script, base+"/")
	cmd.Dir = root
	repoRoot, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	cmd.Env = append(os.Environ(), "NODE_PATH="+filepath.Join(repoRoot, "node_modules"))
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("playwright: %v\n%s", err, out)
	}
	got := string(out)
	for _, want := range []string{`"icon":1`, `"manifest":1`, `"preload":1`, `"warnings":[]`} {
		if !strings.Contains(got, want) {
			t.Errorf("want %s in %s", want, got)
		}
	}
}
