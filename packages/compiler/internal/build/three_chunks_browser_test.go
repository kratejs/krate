package build

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// buildThreeChunksFixture builds testdata/three-chunks (a @krate/three scene
// behind lazy() on / and behind import() on /dyn/) against the workspace's
// runtime, @krate/three and three, and returns the output directory. It
// skips, or fails under KRATE_REQUIRE_E2E, when one of them is missing.
func buildThreeChunksFixture(t *testing.T) string {
	t.Helper()
	e2eEnv(t)
	repo, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	runtimeSrc := filepath.Join(repo, "packages", "runtime")
	if _, err := os.Stat(filepath.Join(runtimeSrc, "dist", "krate-runtime.js")); err != nil {
		requireE2E(t, "the runtime package is not built: %v", err)
		t.Skip("runtime dist not available")
	}
	threePkg := filepath.Join(repo, "packages", "three")
	threeLib := filepath.Join(threePkg, "node_modules", "three")
	if _, err := os.Stat(filepath.Join(threeLib, "package.json")); err != nil {
		requireE2E(t, "three is not installed for packages/three (run pnpm install): %v", err)
		t.Skip("three not installed")
	}
	fixture, err := filepath.Abs(filepath.Join("testdata", "three-chunks"))
	if err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	if err := copyTree(t, filepath.Join(fixture, "src"), filepath.Join(root, "src")); err != nil {
		t.Fatal(err)
	}
	writeProjectFile(t, root, "package.json", `{"name":"three-chunks-fixture","private":true,"type":"module"}`)
	modules := filepath.Join(root, "node_modules")
	if err := os.MkdirAll(filepath.Join(modules, "@krate"), 0755); err != nil {
		t.Fatal(err)
	}
	for link, target := range map[string]string{
		filepath.Join(modules, "@krate", "runtime"): runtimeSrc,
		filepath.Join(modules, "@krate", "three"):   threePkg,
		filepath.Join(modules, "three"):             threeLib,
	} {
		if err := os.Symlink(target, link); err != nil {
			t.Skipf("cannot link %s: %v", target, err)
		}
	}
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = true
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	return cfg.OutDir
}

// oneFile returns the content of the single file matching pattern under dir.
func oneFile(t *testing.T, dir, pattern string) string {
	t.Helper()
	matches, _ := filepath.Glob(filepath.Join(dir, pattern))
	if len(matches) != 1 {
		t.Fatalf("expected one %s in %s, got %v", pattern, dir, matches)
	}
	data, err := os.ReadFile(matches[0])
	if err != nil {
		t.Fatal(err)
	}
	return string(data)
}

// A @krate/three scene behind lazy() or import() takes three.js and the
// engine out of the page script: they are in the chunk the scene loads from.
func TestThreeSceneChunksCarryTheEngine(t *testing.T) {
	t.Parallel()
	out := buildThreeChunksFixture(t)
	const engine = "WebGLRenderer"
	for name, tc := range map[string]struct{ page, chunk string }{
		"lazy()":   {oneFile(t, out, "index.*.js"), oneFile(t, out, "lazy-Scene.*.js")},
		"import()": {oneFile(t, filepath.Join(out, "dyn"), "index.*.js"), oneFile(t, filepath.Join(out, "chunks"), "entry-*.js")},
	} {
		if strings.Contains(tc.page, engine) || len(tc.page) > 4096 {
			t.Errorf("%s: the page script is %d bytes and holds the engine: %v", name, len(tc.page), strings.Contains(tc.page, engine))
		}
		if !strings.Contains(tc.chunk, engine) {
			t.Errorf("%s: the chunk (%d bytes) does not hold three.js", name, len(tc.chunk))
		}
		if strings.Contains(tc.chunk, "React.createElement") {
			t.Errorf("%s: the chunk has React.createElement calls", name)
		}
	}
}

// TestBrowserThreeChunks drives the same fixture in a browser with WebGL:
// each scene mounts from its chunk without page errors, three.js is only
// fetched with the chunk, and a page signal reaches the scene's material.
func TestBrowserThreeChunks(t *testing.T) {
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
	script, err := filepath.Abs(filepath.Join("testdata", "browser_three_chunks.mjs"))
	if err != nil {
		t.Fatal(err)
	}
	outDir := buildThreeChunksFixture(t)
	out, err := exec.Command("node", script, outDir, browser).CombinedOutput()
	if err != nil {
		if strings.Contains(string(out), "Executable doesn't exist") || strings.Contains(string(out), "browserType.launch") {
			requireE2E(t, "%s browser is not installed: %s", browser, out)
		}
		t.Fatalf("browser checks failed: %v\n%s", err, out)
	}
	t.Logf("%s", out)
}

// The @krate/konva Stage is a renderer component with a vendored engine like
// the @krate/three Canvas: behind lazy(), Konva and the engine load with the
// chunk and the page script ships without them.
func TestKonvaStageBehindLazyCarriesTheEngine(t *testing.T) {
	t.Parallel()
	e2eEnv(t)
	repo, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	runtimeSrc := filepath.Join(repo, "packages", "runtime")
	if _, err := os.Stat(filepath.Join(runtimeSrc, "dist", "krate-runtime.js")); err != nil {
		requireE2E(t, "the runtime package is not built: %v", err)
		t.Skip("runtime dist not available")
	}
	konvaPkg := filepath.Join(repo, "packages", "konva")
	konvaLib := filepath.Join(konvaPkg, "node_modules", "konva")
	if _, err := os.Stat(filepath.Join(konvaLib, "package.json")); err != nil {
		requireE2E(t, "konva is not installed for packages/konva (run pnpm install): %v", err)
		t.Skip("konva not installed")
	}
	root := t.TempDir()
	writeProjectFile(t, root, "package.json", `{"name":"konva-lazy","private":true,"type":"module"}`)
	writeProjectFile(t, root, "src/parts/board.tsx", `import { Layer, Rect, Stage } from "@krate/konva";

export function Board(props: { fill: string }) {
  return (
    <Stage width={200} height={100}>
      <Layer>
        <Rect x={10} y={10} width={50} height={50} fill={props.fill} />
      </Layer>
    </Stage>
  );
}
`)
	writeProjectFile(t, root, "src/pages/index.tsx", `import { lazy } from "react";
import { createSignal, Suspense } from "@krate/runtime";

const Board = lazy(() => import("../parts/board").then((m) => ({ default: m.Board })));

export default function Page() {
  const [fill, setFill] = createSignal("red");
  return (
    <main>
      <button id="go" onClick={() => setFill("blue")}>{fill()}</button>
      <Suspense fallback={<p>loading</p>}>
        <Board fill={fill()} />
      </Suspense>
    </main>
  );
}
`)
	modules := filepath.Join(root, "node_modules")
	if err := os.MkdirAll(filepath.Join(modules, "@krate"), 0755); err != nil {
		t.Fatal(err)
	}
	for link, target := range map[string]string{
		filepath.Join(modules, "@krate", "runtime"): runtimeSrc,
		filepath.Join(modules, "@krate", "konva"):   konvaPkg,
		filepath.Join(modules, "konva"):             konvaLib,
	} {
		if err := os.Symlink(target, link); err != nil {
			t.Skipf("cannot link %s: %v", target, err)
		}
	}
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = true
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	page, chunk := oneFile(t, cfg.OutDir, "index.*.js"), oneFile(t, cfg.OutDir, "lazy-Board.*.js")
	const engine = "Konva"
	if strings.Contains(page, engine) || len(page) > 4096 {
		t.Errorf("the page script is %d bytes and holds Konva: %v", len(page), strings.Contains(page, engine))
	}
	if !strings.Contains(chunk, engine) {
		t.Errorf("the lazy chunk (%d bytes) does not hold Konva", len(chunk))
	}
}
