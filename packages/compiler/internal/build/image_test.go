package build

import (
	"image"
	"image/color"
	"maps"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/environ"
)

func solidImage(w, h int) image.Image {
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			img.Set(x, y, color.RGBA{R: uint8(x), G: uint8(y), B: 90, A: 255})
		}
	}
	return img
}

// buildImagePage builds one page and returns its HTML and the build error.
func buildImagePage(t *testing.T, page string, mutate func(*config.Config)) (string, string, error) {
	t.Helper()
	root := t.TempDir()
	writePNG(t, filepath.Join(root, "public", "small.png"), solidImage(200, 100))
	writePNG(t, filepath.Join(root, "public", "square.png"), solidImage(300, 300))
	writeFileRel(t, root, "src/pages/index.tsx", page)
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.PublicDir = filepath.Join(root, "public")
	if mutate != nil {
		mutate(cfg)
	}
	err := New(root, cfg).BuildAll()
	html := ""
	if data, rerr := os.ReadFile(filepath.Join(cfg.OutDir, "index.html")); rerr == nil {
		html = string(data)
	}
	return html, root, err
}

func TestImageRemoteNotAllowedIsBuildError(t *testing.T) {
	t.Parallel()
	_, _, err := buildImagePage(t, `export default function P() {
  return <Image src="https://evil.example/x.png" alt="x" width={10} height={10} />;
}
`, nil)
	if err == nil || !strings.Contains(err.Error(), "KR8802") || !strings.Contains(err.Error(), "remotePatterns") {
		t.Fatalf("want KR8802 mentioning remotePatterns, got %v", err)
	}
}

func TestImageDefaultSizesShrinkBelowRequestedWidth(t *testing.T) {
	t.Parallel()
	html, _, err := buildImagePage(t, `export default function P() {
  return <Image src="/small.png" alt="x" width={200} />;
}
`, nil)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(html, `(max-width: 200px) 100vw, 200px`) {
		i := strings.Index(html, "sizes=")
		t.Fatalf("default sizes should be viewport-aware, got %q", html[i:min(len(html), i+60)])
	}
}

// remotePatterns built in krate.config.ts from a value that only a .env file
// defines: the host builds, other hosts and other schemes or ports do not.
func TestImageRemotePatternsBuiltFromEnvFile(t *testing.T) {
	build := func(src string) error {
		root := t.TempDir()
		writeFileRel(t, root, ".env", "PUBLIC_ASSET_BASE_URL=http://assets.example.test:9000\n")
		writeFileRel(t, root, "krate.config.ts", `const remotePatterns = [{ protocol: 'https', hostname: 'cdn.example.test' }];
if (process.env.PUBLIC_ASSET_BASE_URL) {
  const u = new URL(process.env.PUBLIC_ASSET_BASE_URL);
  remotePatterns.push({ protocol: u.protocol.replace(':', ''), hostname: u.hostname, port: u.port });
}
export default { images: { remotePatterns } };
`)
		writeFileRel(t, root, "src/pages/index.tsx", `export default function P() {
  return <Image src="`+src+`" alt="x" width={10} height={10} />;
}
`)
		files, err := environ.Load(root, "production")
		if err != nil {
			t.Fatal(err)
		}
		prev := environ.Current
		environ.Current = files
		defer func() { environ.Current = prev }()
		cfg, err := config.Load(root)
		if err != nil {
			t.Fatal(err)
		}
		cfg.PagesDir = filepath.Join(root, "src", "pages")
		cfg.OutDir = filepath.Join(root, "dist")
		cfg.PublicDir = filepath.Join(root, "public")
		return New(root, cfg).BuildAll()
	}
	if err := build("http://assets.example.test:9000/a.png"); err != nil {
		t.Fatalf("env-built host should build: %v", err)
	}
	for _, src := range []string{
		"https://assets.example.test:9000/a.png",
		"http://assets.example.test:9001/a.png",
		"http://assets.example.test/a.png",
		"https://evil.example/x.png",
	} {
		if err := build(src); err == nil || !strings.Contains(err.Error(), "KR8802") {
			t.Errorf("%s: want KR8802, got %v", src, err)
		}
	}
}

// screenImage is flat panels and hairline strokes, what a screenshot of an
// interface looks like: a paletted PNG encodes it far smaller than lossy WebP.
func screenImage(w, h int) image.Image {
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	bg := color.RGBA{250, 250, 250, 255}
	bar := color.RGBA{30, 90, 220, 255}
	ink := color.RGBA{20, 20, 20, 255}
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			c := bg
			switch {
			case y < h/8:
				c = bar
			case (y/7)%3 == 0 && (x/5)%4 != 3 && x > w/5:
				c = ink
			}
			img.SetRGBA(x, y, c)
		}
	}
	return img
}

// A WebP source that is bigger than the PNG next to it would be taken first by
// every browser: the page ships the PNG alone, and no .webp reaches dist.
func TestImageDropsWebPLargerThanTheOriginal(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writePNG(t, filepath.Join(root, "public", "screen.png"), screenImage(800, 600))
	writePNG(t, filepath.Join(root, "public", "scene.png"), solidImage(256, 256))
	writeFileRel(t, root, "src/pages/index.tsx", `export default function P() {
  return <main><Image src="/screen.png" alt="" width={400} height={300} /></main>;
}
`)
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.PublicDir = filepath.Join(root, "public")
	if err := New(root, cfg).BuildAll(); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	html := string(data)
	if strings.Contains(html, "image/webp") || strings.Contains(html, ".webp") {
		t.Errorf("a WebP source larger than the PNG was kept:\n%s", html)
	}
	if !strings.Contains(html, "<source type=image/png") || !strings.Contains(html, "<picture") {
		t.Errorf("the PNG source is missing:\n%s", html)
	}
	entries, _ := os.ReadDir(filepath.Join(cfg.OutDir, "_krate", "images"))
	for _, e := range entries {
		if strings.HasSuffix(e.Name(), ".webp") {
			t.Errorf("%s was copied to the output", e.Name())
		}
	}
}

func TestImageCacheRejectsChangedMalformedSource(t *testing.T) {
	for name, page := range map[string]string{
		"direct":  `export default function Page(){return <Image src="/small.png" alt="x" width={96}/>}`,
		"wrapper": `function Frame(props){return <Image {...props}/>};export default function Page(){return <Frame src="/small.png" alt="x" width={96}/>}`,
	} {
		t.Run(name, func(t *testing.T) {
			var cfg *config.Config
			html, root, err := buildImagePage(t, page, func(c *config.Config) { cfg = c })
			if err != nil || !strings.Contains(html, "/_krate/images/") {
				t.Fatalf("initial image build: %v %s", err, html)
			}
			writeFileRel(t, root, "public/small.png", "truncated")
			if err := New(root, cfg).BuildAll(); err == nil || !strings.Contains(err.Error(), "cannot be processed") {
				t.Fatalf("expected transform failure, got %v", err)
			}
			writePNG(t, filepath.Join(root, "public", "small.png"), solidImage(256, 128))
			if err := New(root, cfg).BuildAll(); err != nil {
				t.Fatal(err)
			}
			data, err := os.ReadFile(filepath.Join(cfg.OutDir, "index.html"))
			if err != nil || string(data) == html || !strings.Contains(string(data), "/_krate/images/") {
				t.Fatalf("image did not recover: %v", err)
			}
		})
	}
}

func TestImagePublicationTracksPageAndLayout(t *testing.T) {
	for _, tc := range []struct{ name, layout string }{
		{"page", ""},
		{"layout", "export default function Layout({children}) {return <section><Image src=\"/small.png\" width={96} alt=\"test\"/>{children}</section>}"},
		{"late layout", "function Frame(props){return <Image {...props}/>}; export default function Layout({children}) {return <section><Frame src=\"/small.png\" width={96} alt=\"test\"/>{children}</section>}"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			root := t.TempDir()
			cfg := config.Default()
			cfg.PagesDir = filepath.Join(root, "src/pages")
			cfg.OutDir = filepath.Join(root, "dist")
			cfg.PublicDir = filepath.Join(root, "public")
			photo := filepath.Join(cfg.PublicDir, "small.png")
			writePNG(t, photo, solidImage(200, 100))
			page := `export default function Page() {return <Image src="/small.png" width={96} alt="test"/>}`
			if tc.layout != "" {
				writeFileRel(t, root, "src/pages/_layout.tsx", tc.layout)
				page = `export default function Page() {return <main>Page</main>}`
			}
			writeFileRel(t, root, "src/pages/index.tsx", page)
			build := func() map[string]string {
				t.Helper()
				b := New(root, cfg)
				b.diskCache.enabled = true
				if err := b.BuildAll(); err != nil {
					t.Fatal(err)
				}
				files := map[string]string{}
				dir := filepath.Join(cfg.OutDir, "_krate/images")
				names, err := os.ReadDir(dir)
				if err != nil && !os.IsNotExist(err) {
					t.Fatal(err)
				}
				html := readOut(t, cfg.OutDir, "index.html")
				for _, n := range names {
					if !strings.HasSuffix(n.Name(), ".meta.json") && !strings.Contains(html, n.Name()) {
						t.Errorf("orphan %s", n.Name())
					}
					files[n.Name()] = readOut(t, dir, n.Name())
				}
				return files
			}
			first := build()
			if len(first) < 2 {
				t.Fatal("expected responsive image and metadata")
			}
			if !maps.Equal(first, build()) {
				t.Fatal("replay differs")
			}
			for name := range first {
				if !strings.HasSuffix(name, ".meta.json") {
					if err := os.Remove(filepath.Join(root, ".krate/cache/images", name)); err != nil {
						t.Fatal(err)
					}
					break
				}
			}
			if !maps.Equal(first, build()) {
				t.Fatal("missing cached variant was not regenerated")
			}
			writePNG(t, photo, solidImage(256, 128))
			changed := build()
			if len(changed) < 2 || maps.Equal(first, changed) {
				t.Fatal("source change missed")
			}
			if !maps.Equal(changed, build()) {
				t.Fatal("changed replay differs")
			}
			if err := os.RemoveAll(filepath.Join(root, ".krate")); err != nil {
				t.Fatal(err)
			}
			if !maps.Equal(changed, build()) {
				t.Fatal("warm and clean variant sets differ")
			}
			if tc.layout != "" {
				if err := os.Remove(filepath.Join(cfg.PagesDir, "_layout.tsx")); err != nil {
					t.Fatal(err)
				}
			}
			writeFileRel(t, root, "src/pages/index.tsx", `export default function Page(){return <main>done</main>}`)
			if files := build(); len(files) != 0 {
				t.Fatalf("published %d unused assets", len(files))
			}
		})
	}
}
