package build

import (
	"bytes"
	"compress/gzip"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/andybalholm/brotli"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func writeAsset(t *testing.T, path, content string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0644); err != nil {
		t.Fatal(err)
	}
}

// End-to-end over a real socket: the production middleware chain
// (precompressed -> gzip -> http.FileServer) negotiates the sibling per
// Accept-Encoding and serves the correct bytes.
func TestPrecompressedLiveServer(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	home := "<!doctype html><html><body>" + strings.Repeat("home page content ", 200) + "</body></html>"
	js := "export const x = 1;\n" + strings.Repeat("console.log('y');\n", 200)
	writeAsset(t, filepath.Join(root, "index.html"), home)
	writeAsset(t, filepath.Join(root, "app.js"), js)

	// Exactly what `krate build --precompress` writes.
	n, err := PrecompressOutput(root, true, true)
	if err != nil {
		t.Fatalf("PrecompressOutput: %v", err)
	}
	if n != 4 {
		t.Fatalf("wrote %d siblings, want 4", n)
	}

	handler := precompressedMiddleware(root, gzipMiddleware(http.FileServer(http.Dir(root))))
	srv := httptest.NewServer(handler)
	defer srv.Close()

	// Disable the client's automatic gzip so we observe the wire bytes.
	client := &http.Client{Transport: &http.Transport{DisableCompression: true}}
	get := func(path, accept string) *http.Response {
		t.Helper()
		req, err := http.NewRequest(http.MethodGet, srv.URL+path, nil)
		if err != nil {
			t.Fatal(err)
		}
		if accept != "" {
			req.Header.Set("Accept-Encoding", accept)
		}
		resp, err := client.Do(req)
		if err != nil {
			t.Fatalf("GET %s: %v", path, err)
		}
		return resp
	}

	// 1. Root document negotiated as brotli.
	resp := get("/", "br")
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("GET / status = %d", resp.StatusCode)
	}
	if got := resp.Header.Get("Content-Encoding"); got != "br" {
		t.Fatalf("GET / Content-Encoding = %q, want br", got)
	}
	if !strings.Contains(resp.Header.Get("Vary"), "Accept-Encoding") {
		t.Fatalf("GET / missing Vary: Accept-Encoding")
	}
	body, err := io.ReadAll(brotli.NewReader(resp.Body))
	resp.Body.Close()
	if err != nil || string(body) != home {
		t.Fatalf("GET / br body mismatch (err %v)", err)
	}

	// 2. Same response negotiated as gzip for a gzip-only client.
	resp = get("/", "gzip")
	if got := resp.Header.Get("Content-Encoding"); got != "gzip" {
		t.Fatalf("GET / Content-Encoding = %q, want gzip", got)
	}
	zr, err := gzip.NewReader(resp.Body)
	if err != nil {
		t.Fatalf("gzip reader: %v", err)
	}
	body, _ = io.ReadAll(zr)
	resp.Body.Close()
	if string(body) != home {
		t.Fatal("GET / gzip body mismatch")
	}

	// 3. Static asset at a non-root path, brotli.
	resp = get("/app.js", "br, gzip")
	if got := resp.Header.Get("Content-Encoding"); got != "br" {
		t.Fatalf("GET /app.js Content-Encoding = %q, want br", got)
	}
	if got := resp.Header.Get("Content-Type"); got != "text/javascript; charset=utf-8" {
		t.Fatalf("GET /app.js Content-Type = %q", got)
	}
	body, _ = io.ReadAll(brotli.NewReader(resp.Body))
	resp.Body.Close()
	if string(body) != js {
		t.Fatal("GET /app.js br body mismatch")
	}

	// 4. No Accept-Encoding: identity, and the file server's raw bytes.
	resp = get("/app.js", "")
	if enc := resp.Header.Get("Content-Encoding"); enc != "" {
		t.Fatalf("GET /app.js without Accept-Encoding got encoding %q", enc)
	}
	body, _ = io.ReadAll(resp.Body)
	resp.Body.Close()
	if string(body) != js {
		t.Fatal("GET /app.js identity body mismatch")
	}
}

// Scripts and stylesheets are encoded at brotliScriptLevel (8), other text at
// brotliLevel (6).
func TestPrecompressTextBrotliLevels(t *testing.T) {
	t.Parallel()
	for _, name := range []string{"a.js", "a.css", "a.mjs", "A.JS"} {
		if got := brotliLevelFor(name); got != brotliScriptLevel {
			t.Errorf("brotliLevelFor(%q) = %d, want %d", name, got, brotliScriptLevel)
		}
	}
	for _, name := range []string{"a.html", "a.json", "a.xml", "a.svg", "a.txt", "A.HTML"} {
		if got := brotliLevelFor(name); got != brotliLevel {
			t.Errorf("brotliLevelFor(%q) = %d, want %d", name, got, brotliLevel)
		}
	}
	dir := t.TempDir()
	var src strings.Builder
	for i := 0; i < 4000; i++ {
		fmt.Fprintf(&src, "<li class=\"item-%d\"><a href=\"/p/%d\">Item %d</a></li>\n", i%97, i, i%13)
	}
	data := []byte(src.String())
	for _, name := range []string{"app.js", "page.html"} {
		if err := os.WriteFile(filepath.Join(dir, name), data, 0644); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := PrecompressOutput(dir, true, false); err != nil {
		t.Fatal(err)
	}
	for name, want := range map[string][]byte{"app.js": mustBrotli(t, data, brotliScriptLevel), "page.html": mustBrotli(t, data, brotliLevel)} {
		got, err := os.ReadFile(filepath.Join(dir, name+".br"))
		if err != nil {
			t.Fatal(err)
		}
		if !bytes.Equal(got, want) {
			t.Errorf("%s.br has %d bytes, want %d", name, len(got), len(want))
		}
	}
}

// On real markup-like text the maximum brotli level wins.
func TestPrecompressMarkupMaxLevelWins(t *testing.T) {
	t.Parallel()
	doc, err := os.ReadFile("../../../../packages/web/src/content/docs/reference/config.md")
	if err != nil {
		t.Skip("docs not available")
	}
	if hi, _ := brotliCompressFor("x.html", doc); len(hi) >= len(mustBrotli(t, doc, brotliFallbackLevel)) {
		t.Errorf("a document compressed to %d bytes, not smaller than level %d", len(hi), brotliFallbackLevel)
	}
}

func mustBrotli(t *testing.T, data []byte, level int) []byte {
	t.Helper()
	out, err := brotliCompressLevel(data, level)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

// A precompressed asset served through the gzip writer names Accept-Encoding
// in Vary once.
func TestAddVaryOnce(t *testing.T) {
	t.Parallel()
	h := http.Header{}
	addVary(h, "Accept-Encoding")
	addVary(h, "accept-encoding")
	h.Add("Vary", "Origin")
	addVary(h, "Origin")
	if got := h.Values("Vary"); len(got) != 2 || got[0] != "Accept-Encoding" || got[1] != "Origin" {
		t.Errorf("Vary = %q", got)
	}
}

// A production build with an unset compress config writes both siblings; an
// explicit false is honoured; a dev build writes none.
func TestBuildPrecompressesByDefault(t *testing.T) {
	t.Parallel()
	siblings := func(mut func(*config.Config), dev bool) (br, gz bool) {
		root, cfg := secProject(t)
		cfg.Redirects = nil
		cfg.Compress = config.CompressConfig{}
		if mut != nil {
			mut(cfg)
		}
		b := New(root, cfg)
		defaultPrecompression(b)
		b.DevMode = dev
		if err := b.BuildAll(); err != nil {
			t.Fatalf("BuildAll: %v", err)
		}
		_, e1 := os.Stat(filepath.Join(cfg.OutDir, "index.html.br"))
		_, e2 := os.Stat(filepath.Join(cfg.OutDir, "index.html.gz"))
		return e1 == nil, e2 == nil
	}
	if br, gz := siblings(nil, false); !br || !gz {
		t.Errorf("unset: br=%v gz=%v, want both", br, gz)
	}
	off := false
	if br, gz := siblings(func(c *config.Config) { c.Compress.Gzip = &off }, false); !br || gz {
		t.Errorf("gzip false: br=%v gz=%v, want br only", br, gz)
	}
	if br, gz := siblings(func(c *config.Config) { c.Compress = config.CompressOff() }, false); br || gz {
		t.Errorf("both false: br=%v gz=%v, want none", br, gz)
	}
	if br, gz := siblings(nil, true); br || gz {
		t.Errorf("dev build: br=%v gz=%v, want none", br, gz)
	}
}

func TestPrecompressWorkerResetsBetweenFiles(t *testing.T) {
	t.Parallel()
	var worker compressionWorker
	for i, name := range []string{"a.html", "b.xml", "app.js", "theme.css", "c.html"} {
		raw := bytes.Repeat([]byte(fmt.Sprintf("document %d with some different text\n", i)), 100*(i+1))
		got, err := worker.brotliCompressFor(name, raw)
		if err != nil {
			t.Fatal(err)
		}
		want, err := brotliCompressFor(name, raw)
		if err != nil || !bytes.Equal(got, want) {
			t.Fatalf("%s differs from a fresh encoder, err=%v", name, err)
		}
		decoded, err := io.ReadAll(brotli.NewReader(bytes.NewReader(got)))
		if err != nil || !bytes.Equal(decoded, raw) {
			t.Fatalf("%s did not round trip, err=%v", name, err)
		}
	}
}

// TestPrecompressSameTimestampUpdate verifies that rewriting an output file
// within the same filesystem timestamp tick still updates both .br and .gz
// siblings (both with and without the content-addressed precompress cache).
func TestPrecompressSameTimestampUpdate(t *testing.T) {
	t.Parallel()
	for _, withCache := range []bool{false, true} {
		name := "uncached"
		if withCache {
			name = "cached"
		}
		t.Run(name, func(t *testing.T) {
			out := t.TempDir()
			var cache *precompressCache
			if withCache {
				cache = newPrecompressCache(filepath.Join(t.TempDir(), "precompress"))
			}
			htmlPath := filepath.Join(out, "index.html")
			v1 := []byte("<!doctype html><html><body>" + strings.Repeat("alpha ", 300) + "</body></html>")
			v2 := []byte("<!doctype html><html><body>" + strings.Repeat("omega ", 300) + "</body></html>")
			if err := os.WriteFile(htmlPath, v1, 0644); err != nil {
				t.Fatal(err)
			}
			if _, err := precompressOutput(out, true, true, cache); err != nil {
				t.Fatal(err)
			}
			gzInfo, err := os.Stat(htmlPath + ".gz")
			if err != nil {
				t.Fatal(err)
			}
			sameTime := gzInfo.ModTime()
			if err := os.WriteFile(htmlPath, v2, 0644); err != nil {
				t.Fatal(err)
			}
			if err := os.Chtimes(htmlPath, sameTime, sameTime); err != nil {
				t.Fatal(err)
			}
			if err := os.Chtimes(htmlPath+".br", sameTime, sameTime); err != nil {
				t.Fatal(err)
			}
			if err := os.Chtimes(htmlPath+".gz", sameTime, sameTime); err != nil {
				t.Fatal(err)
			}
			if _, err := precompressOutput(out, true, true, cache); err != nil {
				t.Fatal(err)
			}
			brRaw, err := os.ReadFile(htmlPath + ".br")
			if err != nil {
				t.Fatal(err)
			}
			brDecoded, err := io.ReadAll(brotli.NewReader(bytes.NewReader(brRaw)))
			if err != nil || !bytes.Equal(brDecoded, v2) {
				t.Fatalf(".br sibling stayed stale after same-timestamp rewrite (err=%v)", err)
			}
			gzRaw, err := os.ReadFile(htmlPath + ".gz")
			if err != nil {
				t.Fatal(err)
			}
			gr, err := gzip.NewReader(bytes.NewReader(gzRaw))
			if err != nil {
				t.Fatal(err)
			}
			gzDecoded, err := io.ReadAll(gr)
			_ = gr.Close()
			if err != nil || !bytes.Equal(gzDecoded, v2) {
				t.Fatalf(".gz sibling stayed stale after same-timestamp rewrite (err=%v)", err)
			}
		})
	}
}

func TestPrecompressWorkerMixedSizeClasses(t *testing.T) {
	var doc bytes.Buffer
	for i := 0; i < 512; i++ {
		fmt.Fprintf(&doc, "<a href=\"/station/%d\">Station %d on route %d</a>\n", i, i%37, i%53)
	}
	small := doc.Bytes()
	large := bytes.Repeat(small, 50)
	for _, name := range []string{"page.html", "theme.css"} {
		var worker compressionWorker
		for _, data := range [][]byte{large, small, large} {
			got, err := worker.brotliCompressFor(name, data)
			if err != nil {
				t.Fatal(err)
			}
			want := mustBrotli(t, data, brotliLevelFor(name))
			if !bytes.Equal(got, want) {
				t.Errorf("%s with %d input bytes changed after writer reuse: %d bytes, want %d", name, len(data), len(got), len(want))
			}
		}
	}
}
