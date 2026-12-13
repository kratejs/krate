package build

import (
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func TestMarkActiveLinks(t *testing.T) {
	t.Parallel()

	t.Run("exact and segment matches", func(t *testing.T) {
		doc := `<nav>` +
			`<a href="/" data-krate-link data-prefetch>Home</a>` +
			`<a href="/docs" data-krate-link data-prefetch>Docs</a>` +
			`<a href="/docs-old" data-krate-link data-prefetch>Old</a>` +
			`<a href="/docs/intro" data-krate-link data-prefetch>Intro</a>` +
			`<a href="/docs/intro?tab=2" data-krate-link data-prefetch>IntroTab</a>` +
			`<a href="/docs/intro">Plain</a>` +
			`<a href="https://example.com/docs/intro" data-krate-external>Ext</a>` +
			`</nav>`
		got := markActiveLinks(doc, "/docs/intro", "")

		for _, want := range []string{
			`<a href="/" data-krate-link data-prefetch>Home</a>`,
			`<a href="/docs" data-krate-link data-prefetch data-krate-active="segment">Docs</a>`,
			`<a href="/docs-old" data-krate-link data-prefetch>Old</a>`,
			`<a href="/docs/intro" data-krate-link data-prefetch aria-current="page" data-krate-active="exact">Intro</a>`,
			`<a href="/docs/intro?tab=2" data-krate-link data-prefetch aria-current="page" data-krate-active="exact">IntroTab</a>`,
			`<a href="/docs/intro">Plain</a>`,
			`<a href="https://example.com/docs/intro" data-krate-external>Ext</a>`,
		} {
			if !strings.Contains(got, want) {
				t.Errorf("missing %q in:\n%s", want, got)
			}
		}
	})

	t.Run("basePath and trailing slashes", func(t *testing.T) {
		doc := `<nav>` +
			`<a href="/app/" data-krate-link>Home</a>` +
			`<a href="/app/about/" data-krate-link>About</a>` +
			`</nav>`
		got := markActiveLinks(doc, "/about", "/app")
		if !strings.Contains(got, `<a href="/app/" data-krate-link>Home</a>`) {
			t.Errorf("home link should not be active on /about:\n%s", got)
		}
		if !strings.Contains(got, `<a href="/app/about/" data-krate-link aria-current="page" data-krate-active="exact">About</a>`) {
			t.Errorf("about link should be exact active:\n%s", got)
		}
	})

	t.Run("preserves explicit aria-current and skips dynamic routes and scripts", func(t *testing.T) {
		doc := `<a href="/about" data-krate-link aria-current="step">Step</a>` +
			`<script>const s = '<a href="/about" data-krate-link>x</a>';</script>`
		got := markActiveLinks(doc, "/about", "")
		if !strings.Contains(got, `<a href="/about" data-krate-link aria-current="step" data-krate-active="exact">Step</a>`) {
			t.Errorf("explicit aria-current should be preserved:\n%s", got)
		}
		if !strings.Contains(got, `<script>const s = '<a href="/about" data-krate-link>x</a>';</script>`) {
			t.Errorf("script body must not be modified:\n%s", got)
		}

		dyn := markActiveLinks(`<a href="/posts/[id]" data-krate-link>Post</a>`, "/posts/[id]", "")
		if strings.Contains(dyn, "aria-current") || strings.Contains(dyn, "data-krate-active") {
			t.Errorf("dynamic route shell should not be marked:\n%s", dyn)
		}
	})
}

func TestZeroJSStaticPageMarksActiveLink(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	nav := `export function Nav() {
  return (
    <nav>
      <Link href="/">Home</Link>
      <Link href="/about">About</Link>
      <Link href="/docs">Docs</Link>
      <Link href="/docs/intro">Intro</Link>
    </nav>
  );
}`
	writeFileRel(t, root, "src/components/Nav.tsx", nav)
	writeFileRel(t, root, "src/pages/index.tsx", `import { Nav } from "../components/Nav";
export default function Home() { return <main><Nav /><h1>Home</h1></main>; }`)
	writeFileRel(t, root, "src/pages/about.tsx", `import { Nav } from "../components/Nav";
export default function About() { return <main><Nav /><h1>About</h1></main>; }`)
	writeFileRel(t, root, "src/pages/docs/intro.tsx", `import { Nav } from "../../components/Nav";
export default function Intro() { return <main><Nav /><h1>Intro</h1></main>; }`)

	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = false
	b := New(root, cfg)
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}

	aboutHTML := readOut(t, cfg.OutDir, filepath.Join("about", "index.html"))
	if !strings.Contains(aboutHTML, `href="/about"`) || !strings.Contains(aboutHTML, `aria-current="page"`) || !strings.Contains(aboutHTML, `data-krate-active="exact"`) {
		t.Errorf("zero-JS /about page missing active link markers:\n%s", aboutHTML)
	}
	if strings.Contains(aboutHTML, `<script`) {
		t.Errorf("expected zero-JS /about page without script tags:\n%s", aboutHTML)
	}

	introHTML := readOut(t, cfg.OutDir, filepath.Join("docs", "intro", "index.html"))
	if !strings.Contains(introHTML, `data-krate-active="segment"`) {
		t.Errorf("/docs/intro missing segment marker on /docs link:\n%s", introHTML)
	}
	if !strings.Contains(introHTML, `aria-current="page"`) || !strings.Contains(introHTML, `data-krate-active="exact"`) {
		t.Errorf("/docs/intro missing exact marker on /docs/intro link:\n%s", introHTML)
	}
}
