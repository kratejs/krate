package build

import (
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

func TestRouteInterceptsIn(t *testing.T) {
	t.Parallel()
	route := func(json string) string {
		return `<script type="application/json" id="__krate_route">` + json + `</script>`
	}
	cases := []struct {
		name string
		html string
		want bool
	}{
		{"empty", "", false},
		{"no route info", `<script>var x = "__krate_route"</script>`, false},
		{"layouts only", route(`{"v":1,"chain":[{"id":"a","k":"layout","d":0,"p":true}]}`), false},
		{"slot without intercepts", route(`{"v":1,"chain":[{"id":"a","k":"layout","d":0,"p":true,"s":[{"n":"m","key":"k","scope":"s","src":"page"}]}]}`), false},
		{"slot with intercepts", route(`{"v":1,"chain":[{"id":"a","k":"layout","d":0,"p":true,"s":[{"n":"m","key":"k","scope":"s","src":"page","i":["photo/[id]"]}]}]}`), true},
		{"escaped for a script", route(`{"v":1,"chain":[{"id":"a","k":"layout","d":0,"p":true,"s":[{"n":"m","key":"k","scope":"s","src":"page","i":["photo/<id>"]}]}]}`), true},
		{"fragment info", route(`{"v":1,"frag":{"key":"k","scope":"s","target":"t"}}`), false},
		{"unreadable", route(`{"chain":[`), true},
		{"after other markup", `<div>x</div><script>1</script>` + route(`{"chain":[{"id":"a","k":"layout","d":0,"p":true,"s":[{"n":"m","key":"k","scope":"s","src":"page","i":["a"]}]}]}`), true},
	}
	for _, c := range cases {
		if got := routeInterceptsIn(c.html); got != c.want {
			t.Errorf("%s: routeInterceptsIn = %v, want %v", c.name, got, c.want)
		}
	}
}

func TestRouterDefines(t *testing.T) {
	t.Parallel()
	known := runtimeChunkOptions{Trim: true}
	d := routerDefines("router", known)
	for _, want := range []string{
		"__KRATE_NO_DEV__",
		"__KRATE_NO_INTERCEPT__",
		"__KRATE_NO_VIEWPORT_PREFETCH__",
		"__KRATE_NO_GET_FORMS__",
		"__KRATE_NO_LOADING_OVERLAY__",
	} {
		if d[want] != "true" {
			t.Errorf("plain site missing %s: %v", want, d)
		}
	}
	if len(d) != 5 {
		t.Errorf("plain site defines = %v, want 5", d)
	}
	known.NoViewTransitions = true
	if d := routerDefines("router", known); len(d) != 6 || d["__KRATE_NO_VIEW_TRANSITIONS__"] != "true" {
		t.Errorf("view transitions off: %v", d)
	}
	allUsed := runtimeChunkOptions{
		Usage: runtimeUsage{
			Intercepts:       true,
			ViewportPrefetch: true,
			Forms:            true,
			LoadingOverlay:   true,
		},
	}
	if d := routerDefines("router", allUsed); d != nil {
		t.Errorf("a site using every feature keeps all code: %v", d)
	}
	// Unseen client code keeps markup-scanned features, but production/config
	// defines (__KRATE_NO_DEV__, __KRATE_NO_VIEW_TRANSITIONS__) still apply.
	unknown := runtimeChunkOptions{Trim: true, NoViewTransitions: true, Usage: runtimeUsage{Unknown: true}}
	if d := routerDefines("router", unknown); len(d) != 2 || d["__KRATE_NO_DEV__"] != "true" || d["__KRATE_NO_VIEW_TRANSITIONS__"] != "true" {
		t.Errorf("unseen client code defines = %v", d)
	}
	if d := routerDefines("router-lite", known); d != nil {
		t.Errorf("router-lite has no such code: %v", d)
	}
}

// TestShakenRouterDropsUnreachableFeatures bundles the router with and
// without the defines: unreachable router features go, the rest stays, and
// the result is smaller.
func TestShakenRouterDropsUnreachableFeatures(t *testing.T) {
	t.Parallel()
	in, load := shakenPlan(t, jsRefs(`createSignal(0);`), nil, false, false)
	full, err := bundleShakenRuntime(in, load)
	if err != nil {
		t.Fatal(err)
	}
	in.Defines = map[string]string{
		"__KRATE_NO_DEV__":               "true",
		"__KRATE_NO_INTERCEPT__":         "true",
		"__KRATE_NO_VIEW_TRANSITIONS__":  "true",
		"__KRATE_NO_VIEWPORT_PREFETCH__": "true",
		"__KRATE_NO_GET_FORMS__":         "true",
		"__KRATE_NO_LOADING_OVERLAY__":   "true",
	}
	trimmed, err := bundleShakenRuntime(in, load)
	if err != nil {
		t.Fatal(err)
	}
	for _, marker := range []string{
		"_krate/i",
		"__kint",
		"startViewTransition",
		"viewTransitionName",
		"IntersectionObserver",
		"data-krate-reload",
		"data-krate-loading",
		"[krate router]",
	} {
		if !strings.Contains(full, marker) {
			t.Errorf("the full router lacks %q: update the markers of this test", marker)
		}
		if strings.Contains(trimmed, marker) {
			t.Errorf("the trimmed router still has %q", marker)
		}
	}
	for _, kept := range []string{"popstate", "data-krate-link", "krate.router"} {
		if !strings.Contains(trimmed, kept) {
			t.Errorf("the trimmed router lost %q", kept)
		}
	}
	if len(trimmed) >= len(full) {
		t.Errorf("trimmed %d bytes, full %d", len(trimmed), len(full))
	}
	t.Logf("router runtime: %d bytes, trimmed %d (%d fewer)", len(full), len(trimmed), len(full)-len(trimmed))
}

// TestRouterTrimmedBySite builds small sites and checks which router code
// ships: a site without intercepting routes drops the intercept code, one
// with an intercepting slot keeps it, and View Transitions off drops that
// code.
func TestRouterTrimmedBySite(t *testing.T) {
	t.Parallel()
	page := map[string]string{"src/pages/index.tsx": shakeCounterPage, "public/app.js": `createResource(() => 1);`}
	plain := buildShakeProject(t, page, nil)
	if strings.Contains(plain, "__kint") {
		t.Error("a site without intercepting routes ships the intercept code")
	}
	if !strings.Contains(plain, "startViewTransition") {
		t.Error("View Transitions are on by default and must ship")
	}
	off := buildShakeProject(t, page, func(c *config.Config) { c.ViewTransitions = "off" })
	if strings.Contains(off, "startViewTransition") {
		t.Error("viewTransitions: off still ships the View Transitions code")
	}
	if len(off) >= len(plain) {
		t.Errorf("runtime without View Transitions is %d bytes, with them %d", len(off), len(plain))
	}

	gallery := map[string]string{}
	dir := filepath.Join("testdata", "router_gallery")
	err := filepath.WalkDir(dir, func(p string, d fs.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		data, err := os.ReadFile(p)
		if err != nil {
			return err
		}
		rel, _ := filepath.Rel(dir, p)
		gallery[filepath.ToSlash(rel)] = string(data)
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	withSlots := buildShakeProject(t, gallery, nil)
	if !strings.Contains(withSlots, "__kint") {
		t.Error("a site with an intercepting route lost the intercept code")
	}
}

// TestRouterLoadedAsSeparateChunk checks that a production build keeps the
// router out of the runtime chunk when it can see all the client code: the
// runtime names a router chunk, which holds the router and nothing else
// loads it. Pages with islands or an unscanned script keep it in the runtime.
func TestRouterLoadedAsSeparateChunk(t *testing.T) {
	t.Parallel()
	page := map[string]string{"src/pages/index.tsx": shakeCounterPage, "public/app.js": `createResource(() => 1);`}
	runtime, out := buildShakeProjectOut(t, page, nil)
	routers, _ := filepath.Glob(filepath.Join(out, "chunks", "router.*.js"))
	var files []string
	for _, f := range routers {
		if !strings.HasSuffix(f, ".br") && !strings.HasSuffix(f, ".gz") {
			files = append(files, f)
		}
	}
	if len(files) != 1 {
		t.Fatalf("router chunks: %v", routers)
	}
	router, err := os.ReadFile(files[0])
	if err != nil {
		t.Fatal(err)
	}
	name := filepath.Base(files[0])
	if !strings.Contains(runtime, `"`+name+`"`) {
		t.Errorf("the runtime chunk does not name %s", name)
	}
	for _, marker := range []string{"data-krate-link", "krate:navigate-end"} {
		if strings.Contains(runtime, marker) {
			t.Errorf("the runtime chunk still holds router code (%q)", marker)
		}
		if !strings.Contains(string(router), marker) {
			t.Errorf("the router chunk lacks %q", marker)
		}
	}
	if !strings.Contains(runtime, "krate:router-ready") {
		t.Error("the runtime chunk does not wait for the router chunk")
	}

	dynamic := map[string]string{"src/pages/index.tsx": shakeCounterPage, "public/app.js": `const n = "create" + "Resource"; window[n](() => 1);`}
	whole, out2 := buildShakeProjectOut(t, dynamic, nil)
	if more, _ := filepath.Glob(filepath.Join(out2, "chunks", "router.*.js")); len(more) != 0 {
		t.Errorf("a site with unscanned client code split the router: %v", more)
	}
	if !strings.Contains(whole, "data-krate-link") {
		t.Error("the runtime of a site with unscanned client code lost the router")
	}
}

func TestPruneUnusedSafetyExports(t *testing.T) {
	t.Parallel()
	page := map[string]string{"src/pages/index.tsx": shakeCounterPage}
	runtime := buildShakeProject(t, page, nil)
	for _, unused := range []string{"kratePortalScan", "kratePortalReset", "kratePortalFind", "krateCondReset", "krateCondDetached", "krateDisposeScopes"} {
		if strings.Contains(runtime, unused+":") {
			t.Errorf("plain counter runtime still exposes unused %s", unused)
		}
	}
}
