package build

import (
	"bytes"
	"compress/gzip"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

// TestBrowserScroll builds @krate/scroll twice: a root <SmoothScroll> in a
// Krate layout over static pages (one of them snapping with
// @krate/scroll/snap), and lenis/react code in a "use client" Preact island
// on a server-rendered page, where the build resolves @krate/scroll to its
// island build. It drives them in a browser: wheel input scrolls smoothly
// over several frames and settles, scrollTo with an offset, a hash link,
// a data-lenis-prevent inner scroller, stop/start, soft navigation to the
// top and back to the saved position through the persisting instance, and
// snapping to sections. Neither ships React, and only the snap page ships
// the snap code.
func TestBrowserScroll(t *testing.T) {
	t.Parallel()
	browser := strings.ToLower(strings.TrimSpace(os.Getenv("KRATE_BROWSER")))
	if browser == "" {
		t.Skip("set KRATE_BROWSER=chromium|firefox|webkit to run browser checks")
	}
	if _, err := exec.LookPath("node"); err != nil {
		t.Skip("node is not installed")
	}
	if err := exec.Command("node", "-e", "require.resolve('playwright')").Run(); err != nil {
		requireE2E(t, "playwright is not installed (run pnpm install)")
	}
	repo, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(repo, "packages", "runtime", "dist", "krate-runtime.js")); err != nil {
		requireE2E(t, "the runtime package is not built: %v", err)
	}
	scrollPkg := filepath.Join(repo, "packages", "scroll")
	if _, err := os.Stat(filepath.Join(scrollPkg, "package.json")); err != nil {
		requireE2E(t, "packages/scroll not found: %v", err)
	}
	script, err := filepath.Abs(filepath.Join("testdata", "browser_scroll.mjs"))
	if err != nil {
		t.Fatal(err)
	}
	fixture, err := filepath.Abs(filepath.Join("testdata", "scroll"))
	if err != nil {
		t.Fatal(err)
	}

	root := t.TempDir()
	cfg := setupIslandProject(t, root, true)
	e2eEnv(t)
	if err := os.Remove(filepath.Join(root, "src", "pages", "index.tsx")); err != nil {
		t.Fatal(err)
	}
	if err := copyTree(t, filepath.Join(fixture, "src"), filepath.Join(root, "src")); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(root, "node_modules", "@krate"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := linkRuntimePackage(t, filepath.Join(root, "node_modules", "@krate")); err != nil {
		t.Skipf("cannot link the runtime package: %v", err)
	}
	if err := os.Symlink(scrollPkg, filepath.Join(root, "node_modules", "@krate", "scroll")); err != nil {
		t.Skipf("cannot link %s: %v", scrollPkg, err)
	}
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}

	reactDOM := regexp.MustCompile(`__SECRET_INTERNALS|__CLIENT_INTERNALS_DO_NOT_USE|react-reconciler`)
	_ = filepath.Walk(cfg.OutDir, func(path string, info os.FileInfo, err error) error {
		if err != nil || info.IsDir() || !strings.HasSuffix(path, ".js") {
			return nil
		}
		name := filepath.Base(path)
		if strings.HasPrefix(name, "preact-") {
			return nil
		}
		data, _ := os.ReadFile(path)
		if strings.HasPrefix(name, islandRealSharedStem) || reactDOM.Match(data) {
			t.Errorf("@krate/scroll shipped React in %s", name)
		}
		return nil
	})

	// The snap code ships only with the page that imports it.
	home := scrollPageScripts(t, cfg.OutDir, filepath.Join("k", "index.html"))
	snap := scrollPageScripts(t, cfg.OutDir, filepath.Join("k", "snap", "index.html"))
	if strings.Contains(home.js, "distanceThreshold") {
		t.Errorf("/k ships the snap code")
	}
	if !strings.Contains(snap.js, "distanceThreshold") {
		t.Errorf("/k/snap does not ship the snap code")
	}
	t.Logf("gzipped JS: /k %d B (%d files), /k/snap %d B (%d files)", home.gz, home.files, snap.gz, snap.files)

	if !canStopInProcessServer {
		t.Skip("cannot stop an in-process server on this platform")
	}
	base, err := startKrateServer(t, root, cfg)
	if err != nil {
		t.Fatalf("serve: %v", err)
	}
	out, err := exec.Command("node", script, browser, base).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") || strings.Contains(string(out), "browserType.launch") {
			requireE2E(t, "%s browser is not installed: %s", browser, out)
		}
		t.Fatalf("browser checks failed: %v\n%s", err, out)
	}
	t.Logf("%s", out)
}

type scrollScripts struct {
	js        string
	gz, files int
}

var scrollScriptRef = regexp.MustCompile(`<(?:script[^>]*\ssrc|link[^>]*rel="modulepreload"[^>]*\shref)="([^"]+\.js)"`)

// scrollPageScripts reads the scripts a built page loads (script src and module
// preloads) and their gzipped size.
func scrollPageScripts(t *testing.T, outDir, page string) scrollScripts {
	t.Helper()
	html, err := os.ReadFile(filepath.Join(outDir, page))
	if err != nil {
		t.Fatalf("reading %s: %v", page, err)
	}
	var set scrollScripts
	seen := map[string]bool{}
	for _, m := range scrollScriptRef.FindAllStringSubmatch(string(html), -1) {
		src := strings.SplitN(m[1], "?", 2)[0]
		if seen[src] || strings.HasPrefix(src, "http") {
			continue
		}
		seen[src] = true
		data, err := os.ReadFile(filepath.Join(outDir, filepath.FromSlash(strings.TrimPrefix(src, "/"))))
		if err != nil {
			continue
		}
		var buf bytes.Buffer
		zw, _ := gzip.NewWriterLevel(&buf, gzip.BestCompression)
		_, _ = zw.Write(data)
		_ = zw.Close()
		set.js += string(data)
		set.gz += buf.Len()
		set.files++
	}
	return set
}
