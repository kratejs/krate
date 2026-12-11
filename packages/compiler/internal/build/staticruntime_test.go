package build

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
	"github.com/kratejs/krate/packages/compiler/internal/renderer"
)

func entryManifest(version int, core, router, lite []string) string {
	raw, _ := json.Marshal(runtimeFeatureManifest{
		Version: version,
		Core:    runtimeFeat{File: "krate-core.js", Exports: core},
		Feature: map[string]runtimeFeat{
			"router":      {File: "krate-router.js", Exports: router},
			"router-lite": {File: "krate-router-lite.js", Exports: lite},
		},
	})
	return string(raw)
}

func TestRuntimeExportsEntryPoints(t *testing.T) {
	t.Parallel()
	core, router := renderer.PageScriptCoreExports, renderer.PageScriptRouterExports
	full := entryManifest(1, core, router, router)
	if !runtimeExportsEntryPoints(full, true) || !runtimeExportsEntryPoints(full, false) {
		t.Fatal("a manifest listing every entry point must count")
	}
	cases := map[string]struct {
		raw string
		spa bool
	}{
		"no manifest":            {"", true},
		"unreadable manifest":    {"{", true},
		"unknown version":        {entryManifest(2, core, router, router), true},
		"core lacks one":         {entryManifest(1, core[1:], router, router), true},
		"router lacks it":        {entryManifest(1, core, nil, router), true},
		"lite router lacks it":   {entryManifest(1, core, router, nil), false},
		"optional feature only":  {entryManifest(1, core[:len(core)-1], append([]string{core[len(core)-1]}, router...), router), true},
		"manifest has no router": {`{"version":1,"core":{"file":"c.js","exports":["krateOwner"]}}`, true},
	}
	for name, c := range cases {
		if runtimeExportsEntryPoints(c.raw, c.spa) {
			t.Errorf("%s: must keep the probes", name)
		}
	}
}

// TestShippedRuntimeExportsEntryPoints fails when the runtime package stops
// exporting a probed name from the pieces every runtime chunk holds, which
// would silently keep the probes in every page script.
func TestShippedRuntimeExportsEntryPoints(t *testing.T) {
	t.Parallel()
	repoRoot, _ := loadFeatureManifest(t)
	raw := loadNamedBundleFromDisk(repoRoot, "krate-features.json")
	for _, spa := range []bool{true, false} {
		if !runtimeExportsEntryPoints(raw, spa) {
			t.Errorf("spa=%v: the built runtime does not export every page script entry point", spa)
		}
	}
}

const staticRuntimePage = `import { createSignal, createEffect } from '@krate/runtime';
function Note() {
  createEffect(() => console.log('shown'));
  return <p>note</p>;
}
export default function Page() {
  const [open, setOpen] = createSignal(false);
  return <main><button onClick={() => setOpen(!open())}>toggle</button>{open() && <Note />}</main>;
}`

// staticRuntimeProject builds files next to a copy of the built runtime, with
// the feature manifest edited by edit, and returns the page script and the
// runtime chunk.
func staticRuntimeProject(t *testing.T, files map[string]string, edit func(*runtimeFeatureManifest), dev bool) (cfg *config.Config, page, runtime string) {
	t.Helper()
	repoRoot, m := loadFeatureManifest(t)
	root := t.TempDir()
	provideRuntime(t, root)
	src := filepath.Join(repoRoot, "packages", "runtime", "dist")
	dst := filepath.Join(root, "packages", "runtime", "dist")
	names := []string{m.Core.File}
	for _, f := range m.Feature {
		names = append(names, f.File)
	}
	for mod := range m.ESM {
		names = append(names, mod)
	}
	for _, name := range names {
		data, err := os.ReadFile(filepath.Join(src, name))
		if err != nil {
			t.Fatal(err)
		}
		writeFileRel(t, dst, name, string(data))
	}
	if edit != nil {
		edit(&m)
	}
	raw, err := json.Marshal(m)
	if err != nil {
		t.Fatal(err)
	}
	writeFileRel(t, dst, "krate-features.json", string(raw))
	for rel, content := range files {
		writeFileRel(t, root, rel, content)
	}
	cfg = config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	b := New(root, cfg)
	b.DevMode = dev
	if out, err := captureBuild(b); err != nil {
		t.Fatalf("BuildAll: %v\n%s", err, out)
	}
	page = readOutput(t, cfg, "index*.js")
	chunks, _ := filepath.Glob(filepath.Join(cfg.OutDir, "chunks", "runtime.*.js"))
	if len(chunks) != 1 {
		t.Fatalf("runtime chunks: %v", chunks)
	}
	data, err := os.ReadFile(chunks[0])
	if err != nil {
		t.Fatal(err)
	}
	return cfg, page, string(data)
}

func TestProductionPageScriptCallsRuntimeDirectly(t *testing.T) {
	t.Parallel()
	_, page, runtime := staticRuntimeProject(t, map[string]string{"src/pages/index.tsx": staticRuntimePage}, nil, false)
	if strings.Contains(page, "typeof krate") || strings.Contains(page, "typeof reinitRouter") {
		t.Errorf("page script still probes the runtime:\n%s", page)
	}
	// Every directly called name must be defined by the shipped runtime.
	for _, name := range []string{"krateRefsHold", "krateOwner", "krateMount", "krateMountPortals", "krateRefsFlush", "krateMountFields", "reinitRouter"} {
		if !strings.Contains(page, name) {
			t.Errorf("page script does not use %s:\n%s", name, page)
		}
		if !regexp.MustCompile(`\b` + name + `\b`).MatchString(runtime) {
			t.Errorf("runtime chunk does not define window.%s", name)
		}
	}
}

func TestOlderRuntimeKeepsProbes(t *testing.T) {
	t.Parallel()
	_, page, _ := staticRuntimeProject(t, map[string]string{"src/pages/index.tsx": staticRuntimePage}, func(m *runtimeFeatureManifest) {
		var kept []string
		for _, name := range m.Core.Exports {
			if name != "krateRefsHold" {
				kept = append(kept, name)
			}
		}
		m.Core.Exports = kept
	}, false)
	if !strings.Contains(page, "typeof krateRefsHold") || !strings.Contains(page, "typeof reinitRouter") {
		t.Errorf("page script must probe a runtime that lacks an entry point:\n%s", page)
	}
}

func TestDevBuildKeepsRuntimeProbes(t *testing.T) {
	t.Parallel()
	_, page, _ := staticRuntimeProject(t, map[string]string{"src/pages/index.tsx": staticRuntimePage}, nil, true)
	if !strings.Contains(page, "typeof krateRefsHold") {
		t.Errorf("dev page script must keep the probes:\n%s", page)
	}
}

func TestProductionLazyChunkCallsRuntimeDirectly(t *testing.T) {
	t.Parallel()
	cfg, _, _ := staticRuntimeProject(t, map[string]string{
		"src/components/Panel.tsx": `import { createSignal, createEffect } from '@krate/runtime';
export function Panel() {
  const [n, setN] = createSignal(0);
  createEffect(() => console.log(n()));
  return <button onClick={() => setN(n() + 1)}>{n()}</button>;
}`,
		"src/pages/index.tsx": `import { lazy, Suspense } from 'react';
const Panel = lazy(() => import('../components/Panel').then((m) => m.Panel));
export default function Page() {
  return <main><Suspense fallback={<i>wait</i>}><Panel /></Suspense></main>;
}`,
	}, nil, false)
	chunks, _ := filepath.Glob(filepath.Join(cfg.OutDir, "lazy-Panel.*.js"))
	if len(chunks) != 1 {
		t.Fatalf("lazy chunks: %v", chunks)
	}
	data, err := os.ReadFile(chunks[0])
	if err != nil {
		t.Fatal(err)
	}
	if code := string(data); strings.Contains(code, "typeof krate") || !strings.Contains(code, "krateOwner") {
		t.Errorf("lazy chunk must call the runtime directly:\n%s", code)
	}
}

// TestStaticRuntimeHydratesHeadless runs a production page whose script calls
// the shipped runtime directly, and whose layout-like component registered
// nothing for the props only the server read.
func TestStaticRuntimeHydratesHeadless(t *testing.T) {
	t.Parallel()
	page := `import { createSignal, createEffect, onCleanup } from '@krate/runtime';
function Note(props) {
  createEffect(() => { window.__shown = props.text; onCleanup(() => { window.__shown = 'gone'; }); });
  return <p id="note">note</p>;
}
function Shell(props) {
  const [open, setOpen] = createSignal(false);
  function Row(props) { return <b>{props.text}</b>; }
  return <main><button id="toggle" onClick={() => setOpen(!open())}>{props.heading}</button>{open() && <Note text="shown" />}<span id="state">{open() ? 'open' : 'closed'}</span></main>;
}
export default function Page() {
  return <Shell heading="Toggle" tree={["only-the-server-reads-this"]} />;
}`
	runHeadlessProject(t, map[string]string{"src/pages/index.tsx": page}, `
const pageCode = fs.readFileSync(process.env.KRATE_PAGE, 'utf8');
if (pageCode.includes('typeof krate')) fail('page script probes the runtime');
if (pageCode.includes('only-the-server-reads-this')) fail('server-only prop shipped');
const text = (id) => win.document.getElementById(id)?.textContent;
const tick = () => new Promise((resolve) => setTimeout(resolve, 50));
for (let i = 0; i < 2; i++) {
  win.document.getElementById('toggle').click();
  await tick();
  if (text('state') !== 'open' || win.__shown !== 'shown' || !text('note')) fail('open ' + i + ': ' + text('state') + ' ' + win.__shown);
  win.document.getElementById('toggle').click();
  await tick();
  if (text('state') !== 'closed' || win.__shown !== 'gone') fail('close ' + i + ': ' + text('state') + ' ' + win.__shown);
}
if (win.__krateErrs.length) fail(win.__krateErrs.join('\n'));
`, nil)
}

func TestStaticRuntimeChangesPageCacheFingerprint(t *testing.T) {
	t.Parallel()
	c := newBuildDiskCache(t.TempDir(), "cfg", true)
	c.setStaticRuntime(false)
	probing := c.fingerprint
	c.setStaticRuntime(true)
	if c.fingerprint == probing {
		t.Error("a cached page script must not be replayed against a runtime decided differently")
	}
}
