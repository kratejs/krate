package build

import (
	"bytes"
	"encoding/json"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"io"
	"math/rand/v2"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/evanw/esbuild/pkg/api"
	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// TestSSRDynamicRouteParamsE2E boots the staged SSR renderer driver against a
// dynamic route ([id]) manifest and verifies that params extracted by the Go
// server are injected into the page component's props at render time - not
// dropped as the placeholder/officially-empty props.
func TestSSRDynamicRouteParamsE2E(t *testing.T) {
	t.Parallel()
	node, err := exec.LookPath("node")
	if err != nil {
		requireE2E(t, "node not available: %v", err)
	}

	repoRoot, err := repoRootPath()
	if err != nil {
		t.Fatal(err)
	}
	runtimeSrc := filepath.Join(repoRoot, "packages", "runtime", "src")
	serverTS := filepath.Join(runtimeSrc, "server.ts")
	if _, err := os.Stat(serverTS); err != nil {
		requireE2E(t, "@krate/runtime server source not found: %v", err)
	}

	fakeRoot := t.TempDir()
	outDir := filepath.Join(fakeRoot, "dist")

	// Page bundle: a dynamic SSR page that renders its `params.id`.
	pageSrc := `
export default function VideoPage(props) {
  return <div class="page">video-{props.params ? props.params.id : "missing"}</div>;
}
`
	bundleDir := filepath.Join(outDir, ".krate", "server-bundles")
	if err := os.MkdirAll(bundleDir, 0755); err != nil {
		t.Fatal(err)
	}
	bundlePath := filepath.Join(bundleDir, "video.test.server.mjs")

	res := api.Build(api.BuildOptions{
		AbsWorkingDir:   repoRoot,
		Bundle:          true,
		Format:          api.FormatESModule,
		Platform:        api.PlatformNode,
		Outfile:         bundlePath,
		Write:           true,
		JSX:             api.JSXAutomatic,
		JSXSideEffects:  false,
		JSXImportSource: "@krate/runtime/server",
		Plugins: []api.Plugin{{
			Name: "krate-ssr-e2e-alias",
			Setup: func(build api.PluginBuild) {
				build.OnResolve(api.OnResolveOptions{Filter: `^@krate/runtime/server(/|$)`},
					func(args api.OnResolveArgs) (api.OnResolveResult, error) {
						spec := strings.TrimPrefix(args.Path, "@krate/runtime/server/")
						if spec == args.Path || spec == "" {
							// bare `@krate/runtime/server`
							return api.OnResolveResult{Path: serverTS}, nil
						}
						// subpath like "jsx-runtime" -> try server-<name>.ts then <name>.ts
						candidates := []string{
							filepath.Join(runtimeSrc, "server-"+spec+".ts"),
							filepath.Join(runtimeSrc, spec+".ts"),
						}
						for _, c := range candidates {
							if _, err := os.Stat(c); err == nil {
								return api.OnResolveResult{Path: c}, nil
							}
						}
						return api.OnResolveResult{}, fmt.Errorf("alias: %s not found", args.Path)
					})
			},
		}},
		Stdin: &api.StdinOptions{
			Loader:     api.LoaderTSX,
			Contents:   pageSrc,
			Sourcefile: "video/[id].tsx",
		},
	})
	if len(res.Errors) > 0 {
		t.Fatalf("page bundle failed: %s", res.Errors[0].Text)
	}

	// server-manifest.json in the shape the renderer expects.
	man := ServerManifest{
		Pages: []ManifestPage{{
			Route:      "/video/[id]",
			Source:     filepath.Join(fakeRoot, "video", "[id].tsx"),
			Mode:       "ssr",
			BundlePath: ".krate/server-bundles/video.test.server.mjs",
		}},
	}
	mData, _ := json.Marshal(man)
	if err := os.WriteFile(filepath.Join(outDir, "server-manifest.json"), mData, 0644); err != nil {
		t.Fatal(err)
	}

	staged := stageServerRenderer(os.Stderr, repoRoot, outDir)
	if staged == "" {
		t.Fatal("stageServerRenderer returned empty path")
	}

	port := freePort(t)
	cmd := exec.Command(node, staged)
	cmd.Env = append(os.Environ(),
		fmt.Sprintf("KRATE_SSR_PORT=%d", port),
		fmt.Sprintf("KRATE_MANIFEST=%s", filepath.Join(outDir, "server-manifest.json")),
		fmt.Sprintf("KRATE_ROOT=%s", fakeRoot),
	)
	cmd.Stdout = os.Stdout
	cmd.Stderr = os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatalf("starting renderer: %v", err)
	}
	defer func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
	}()

	base := fmt.Sprintf("http://localhost:%d", port)
	ready := false
	for i := 0; i < 50; i++ {
		resp, err := http.Get(base + "/__krate/ssr/health")
		if err == nil {
			resp.Body.Close()
			if resp.StatusCode == 200 {
				ready = true
				break
			}
		}
		time.Sleep(100 * time.Millisecond)
	}
	if !ready {
		t.Fatal("renderer did not become ready")
	}

	// Render /video/abc123 with the Go-forwarded params.
	html := renderForParams(t, base, "/video/[id]", "video/abc123", map[string]string{"id": "abc123"}, nil)
	if !strings.Contains(html, "video-abc123") {
		t.Errorf("expected param id rendered, got HTML: %q", html)
	}

	// Without params the page must still render (no crash) and signal it.
	html = renderForParams(t, base, "/video/[id]", "video/xyz", nil, nil)
	if !strings.Contains(html, "video-missing") {
		t.Errorf("expected props fallback without params, got HTML: %q", html)
	}
}

func renderForParams(t *testing.T, base, route, url string, params, query map[string]string) string {
	t.Helper()
	body := map[string]interface{}{
		"route":   route,
		"url":     url,
		"method":  "GET",
		"params":  params,
		"query":   query,
		"regions": []map[string]string{{"id": "page", "kind": "page"}},
	}
	data, _ := json.Marshal(body)
	resp, err := http.Post(base+"/__krate/regions", "application/json", bytes.NewReader(data))
	if err != nil {
		t.Fatalf("regions request: %v", err)
	}
	defer resp.Body.Close()
	out, _ := io.ReadAll(resp.Body)
	if resp.StatusCode != 200 {
		t.Fatalf("regions status %d: %s", resp.StatusCode, out)
	}
	// NDJSON: one region frame + one end frame.
	var frame struct {
		Type string `json:"type"`
		ID   string `json:"id,omitempty"`
		HTML string `json:"html,omitempty"`
		Err  string `json:"error,omitempty"`
	}
	for _, line := range strings.Split(string(out), "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		if err := json.Unmarshal([]byte(line), &frame); err != nil {
			t.Fatalf("unmarshal region frame: %v\nline: %s", err, line)
		}
		if frame.Type == "region" && frame.ID == "page" {
			return frame.HTML
		}
		if frame.Type == "error" {
			t.Fatalf("region error: %s", frame.Err)
		}
	}
	t.Fatalf("no page region frame in response:\n%s", out)
	return ""
}

// freePort returns a server port P for which P+1 (API/action sidecar) and
// P+10 (SSR renderer) are free too, and reserves the block for the rest of
// the test binary so servers started in parallel never get overlapping ports.
// It prefers ports below the OS ephemeral range and checks both loopback and
// wildcard addresses so parallel tests cannot race with outbound sockets.
func freePort(t *testing.T) int {
	t.Helper()
	reservedPortsMu.Lock()
	defer reservedPortsMu.Unlock()
	tryBlock := func(port int) bool {
		if port < 1024 || port+10 > 65535 {
			return false
		}
		for _, p := range []int{port, port + 1, port + 10} {
			if reservedPorts[p] || !portFree(p) {
				return false
			}
		}
		for p := port; p <= port+10; p++ {
			reservedPorts[p] = true
		}
		return true
	}
	lo, _ := ephemeralPortRange()
	if base := max(1024, lo/2); base+10 < lo {
		for attempt := 0; attempt < 128; attempt++ {
			if p := base + rand.IntN(lo-10-base); tryBlock(p) {
				return p
			}
		}
	}
	for attempt := 0; attempt < 100; attempt++ {
		l, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		port := l.Addr().(*net.TCPAddr).Port
		l.Close()
		if tryBlock(port) {
			return port
		}
	}
	t.Fatal("freePort: no free port block found")
	return 0
}

var (
	reservedPortsMu sync.Mutex
	reservedPorts   = map[int]bool{}
)

func portBindable(port int) bool {
	return portFree(port)
}

// TestSSRDynamicImageDeliveryAndModuleGraphReload verifies that a dynamic SSR
// route serves both imported local assets and public images over HTTP, and that
// editing an imported helper module and local image invalidates the live SSR
// module graph and serves the updated HTML and hashed asset.
func TestSSRDynamicImageDeliveryAndModuleGraphReload(t *testing.T) {
	t.Parallel()
	png1 := "PNG-V1-BYTES-ALPHA"
	png2 := "PNG-V2-BYTES-OMEGA"
	var heroBuf bytes.Buffer
	heroImg := image.NewRGBA(image.Rect(0, 0, 20, 20))
	for y := 0; y < 20; y++ {
		for x := 0; x < 20; x++ {
			heroImg.SetRGBA(x, y, color.RGBA{R: 40, G: 120, B: 200, A: 255})
		}
	}
	if err := png.Encode(&heroBuf, heroImg); err != nil {
		t.Fatal(err)
	}
	hero := heroBuf.String()
	d := startDevRun(t, map[string]string{
		"src/pages/index.tsx":    "export default function Home() { return <h1>home</h1>; }\n",
		"public/hero.png":        hero,
		"src/lib/badge.ts":       `export function badge() { return "badge-v1"; }` + "\n",
		"src/pages/item/dot.png": png1,
		"src/pages/item/[id].tsx": `import pic from "./dot.png";
import { badge } from "../../lib/badge";
export const config = { ssr: true };
export default function ItemPage(props: { params?: { id?: string } }) {
  return (
    <main>
      <h1>item-{props.params?.id}</h1>
      <p>{badge()}</p>
      <img className="local" src={pic} alt="local" />
      <Image src="/hero.png" alt="hero" width={20} height={20} />
    </main>
  );
}
`,
	}, func(cfg *config.Config) {
		cfg.PublicDir = filepath.Join(filepath.Dir(filepath.Dir(cfg.PagesDir)), "public")
	})
	if !d.hub.Snapshot().BuildOK {
		t.Fatalf("initial build failed:\n%s", d.logs())
	}
	getBytes := func(path string) (int, []byte) {
		t.Helper()
		resp, err := http.Get(d.base + path)
		if err != nil {
			t.Fatalf("GET %s: %v", path, err)
		}
		defer resp.Body.Close()
		body, err := io.ReadAll(resp.Body)
		if err != nil {
			t.Fatalf("read %s: %v", path, err)
		}
		return resp.StatusCode, body
	}
	html1 := d.waitBody(t, "/item/42/", "badge-v1")
	if !strings.Contains(html1, "item-42") {
		t.Fatalf("initial SSR response missing item-42:\n%s", html1)
	}
	assetRe := regexp.MustCompile(`/assets/dot-[a-z0-9]+\.png`)
	assetURL1 := assetRe.FindString(html1)
	if assetURL1 == "" {
		t.Fatalf("initial SSR response missing hashed dot.png asset URL:\n%s", html1)
	}
	if code, body := getBytes(assetURL1); code != http.StatusOK || string(body) != png1 {
		t.Fatalf("GET %s = %d %q, want 200 %q", assetURL1, code, string(body), png1)
	}
	if code, body := getBytes("/hero.png"); code != http.StatusOK || string(body) != hero {
		t.Fatalf("GET /hero.png = %d %q, want 200 %q", code, string(body), hero)
	}

	// Update both the helper module and the local imported image and verify the
	// dev watcher rebuilds and invalidates the live SSR module graph.
	d.write(t, "src/pages/item/dot.png", png2)
	d.write(t, "src/lib/badge.ts", `export function badge() { return "badge-v2"; }`+"\n")
	html2 := d.waitBody(t, "/item/42/", "badge-v2")
	assetURL2 := assetRe.FindString(html2)
	if assetURL2 == "" || assetURL2 == assetURL1 {
		t.Fatalf("updated SSR response did not get a new asset URL: old=%q new=%q\n%s", assetURL1, assetURL2, html2)
	}
	if code, body := getBytes(assetURL2); code != http.StatusOK || string(body) != png2 {
		t.Fatalf("GET %s = %d %q, want 200 %q", assetURL2, code, string(body), png2)
	}
}
