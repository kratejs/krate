package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kratejs/krate/packages/compiler/internal/config"
)

// writeFakePackage writes an npm package whose module exports the named
// functions; each returns a marker string the tests look for in the output.
func writeFakePackage(t *testing.T, root, name, source string) {
	t.Helper()
	writeFileRel(t, root, "node_modules/"+name+"/package.json", `{"name":"`+name+`","version":"1.0.0","type":"module","main":"index.js"}`)
	writeFileRel(t, root, "node_modules/"+name+"/index.js", source)
}

// buildLazyProject builds files as a project and returns the page script and
// the lazy chunks by component name.
func buildLazyProject(t *testing.T, root string, minify bool) (page string, lazy map[string]string) {
	t.Helper()
	cfg := config.Default()
	cfg.PagesDir = filepath.Join(root, "src", "pages")
	cfg.OutDir = filepath.Join(root, "dist")
	cfg.Minify = minify
	if out, err := captureBuild(New(root, cfg)); err != nil {
		t.Fatalf("build: %v\n%s", err, out)
	}
	scripts, _ := filepath.Glob(filepath.Join(cfg.OutDir, "index.*.js"))
	if len(scripts) != 1 {
		t.Fatalf("expected one page script, got %v", scripts)
	}
	data, err := os.ReadFile(scripts[0])
	if err != nil {
		t.Fatal(err)
	}
	lazy = map[string]string{}
	chunks, _ := filepath.Glob(filepath.Join(cfg.OutDir, "lazy-*.js"))
	for _, c := range chunks {
		code, err := os.ReadFile(c)
		if err != nil {
			t.Fatal(err)
		}
		name := strings.TrimPrefix(filepath.Base(c), "lazy-")
		lazy[name[:strings.IndexByte(name, '.')]] = string(code)
	}
	return string(data), lazy
}

// A component rendered inside an element of a lazy() component has an id of
// its own. Its props are registered by the lazy component's scope, so its
// scope must run in the chunk, after that one.
func TestLazyChunkTakesNestedComponents(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "src/parts/panel.tsx", `
		import { createSignal } from "@krate/runtime";
		function Inner(props: { label: string }) {
			const [n, setN] = createSignal(0);
			return <button id="inner" onClick={() => setN(n() + 1)}>{props.label} {n()}</button>;
		}
		export function Panel(props: { label: string }) {
			return <div id="wrap"><Inner label={props.label} /></div>;
		}
	`)
	writeFileRel(t, root, "src/pages/index.tsx", `
		import { lazy } from "react";
		import { createSignal, Suspense } from "@krate/runtime";
		const Panel = lazy(() => import("../parts/panel").then((m) => ({ default: m.Panel })));
		export default function Page() {
			const [label, setLabel] = createSignal("a");
			return <main>
				<button id="go" onClick={() => setLabel("b")}>{label()}</button>
				<Suspense fallback={<p>loading</p>}><Panel label={label()} /></Suspense>
			</main>;
		}
	`)
	page, lazy := buildLazyProject(t, root, false)
	chunk := lazy["Panel"]
	if chunk == "" {
		t.Fatalf("no lazy-Panel chunk; page script:\n%s", page)
	}
	if strings.Contains(page, "Inner_c0\",") || strings.Contains(page, "setN(") {
		t.Errorf("the nested component hydrates in the page script, before its lazy parent registered its props:\n%s", page)
	}
	reg := strings.Index(chunk, `__krate_props["`)
	scope := strings.Index(chunk, "// component ")
	inner := strings.LastIndex(chunk, "// component ")
	if reg < 0 || inner <= scope || !strings.Contains(chunk[inner:], "setN(") {
		t.Errorf("expected the lazy component's scope, then the nested component's scope, in the chunk:\n%s", chunk)
	}
	if strings.Count(page, "__krateLazy(") != 1 {
		t.Errorf("expected one __krateLazy call:\n%s", page)
	}
}

// A package only a lazy chunk uses is bundled into the chunk: the page script
// ships without it. A package the page script uses too stays one instance,
// which the chunk reads from the page.
func TestLazyChunkCarriesItsPackages(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "package.json", `{"name":"lazy-vendor","private":true,"type":"module"}`)
	writeFakePackage(t, root, "chunklib", `export function chunkOnly(n) { return "marker-chunklib-" + n; }`)
	writeFakePackage(t, root, "pagelib", `export function pageOnly(n) { return "marker-pagelib-" + n; }`)
	writeFakePackage(t, root, "bothlib", `export const calls = []; export function both(n) { calls.push(n); return "marker-bothlib-" + n; }`)
	writeFileRel(t, root, "src/parts/panel.tsx", `
		import { createSignal } from "@krate/runtime";
		import { chunkOnly } from "chunklib";
		import { both } from "bothlib";
		export function Panel() {
			const [n, setN] = createSignal(0);
			return <button id="panel" onClick={() => setN(chunkOnly(n()).length + both(n()).length)}>{n()}</button>;
		}
	`)
	writeFileRel(t, root, "src/pages/index.tsx", `
		import { lazy } from "react";
		import { createSignal, Suspense } from "@krate/runtime";
		import { pageOnly } from "pagelib";
		import { both } from "bothlib";
		const Panel = lazy(() => import("../parts/panel").then((m) => ({ default: m.Panel })));
		export default function Page() {
			const [n, setN] = createSignal(0);
			return <main>
				<button id="go" onClick={() => setN(pageOnly(n()).length + both(n()).length)}>{n()}</button>
				<Suspense fallback={<p>loading</p>}><Panel /></Suspense>
			</main>;
		}
	`)
	page, lazy := buildLazyProject(t, root, false)
	chunk := lazy["Panel"]
	if chunk == "" {
		t.Fatalf("no lazy-Panel chunk; page script:\n%s", page)
	}
	for marker, want := range map[string][2]int{
		"marker-chunklib-": {0, 1},
		"marker-pagelib-":  {1, 0},
		"marker-bothlib-":  {1, 0},
	} {
		if got := strings.Count(page, marker); got != want[0] {
			t.Errorf("page script: %d copies of %s, want %d", got, marker, want[0])
		}
		if got := strings.Count(chunk, marker); got != want[1] {
			t.Errorf("lazy chunk: %d copies of %s, want %d", got, marker, want[1])
		}
	}
	if !strings.Contains(page, `["lazy:`) || !strings.Contains(page, "={both:both}") {
		t.Errorf("expected the page script to publish the shared binding for its chunk:\n%s", tail(page, 1200))
	}
	if !strings.Contains(chunk, "both=__krateShared.both") || !strings.Contains(chunk, `chunkOnly=__krateVendor["chunkOnly"]`) {
		t.Errorf("expected the chunk to read both from the page and bundle chunkOnly:\n%s", chunk)
	}
}

// The generated entry is not one of a vendor bundle's files, whatever path
// esbuild names it by: under a project root reached through a symlink (a
// macOS temp dir) the entry carries a relative prefix, and counting it made
// every two bundles of a page look like they share a file.
func TestVendorBundleInputsLeaveOutTheEntry(t *testing.T) {
	t.Parallel()
	meta := `{"inputs":{"../../private/var/x/krate-vendor.js":{},"krate-vendor.js":{},"<define:process.env>":{},"node_modules/chunklib/index.js":{}}}`
	got := vendorBundleInputs(meta)
	if len(got) != 1 || !got["node_modules/chunklib/index.js"] {
		t.Errorf("inputs = %v, want only the package file", got)
	}
}

// Two bundles of one page never hold the same module: a chunk's package that
// imports a module the page script's bundle holds moves to the page script.
func TestLazyChunkPackageSharingAModuleStaysInPage(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "package.json", `{"name":"lazy-overlap","private":true,"type":"module"}`)
	writeFakePackage(t, root, "corelib", `export const state = { n: 0 }; export function bump() { return "marker-corelib-" + ++state.n; }`)
	writeFakePackage(t, root, "pageui", `import { bump } from "corelib"; export function pageUI() { return "marker-pageui-" + bump(); }`)
	writeFakePackage(t, root, "chunkui", `import { bump } from "corelib"; export function chunkUI() { return "marker-chunkui-" + bump(); }`)
	writeFileRel(t, root, "src/parts/panel.tsx", `
		import { createSignal } from "@krate/runtime";
		import { chunkUI } from "chunkui";
		export function Panel() {
			const [s, setS] = createSignal("");
			return <button id="panel" onClick={() => setS(chunkUI())}>{s()}</button>;
		}
	`)
	writeFileRel(t, root, "src/pages/index.tsx", `
		import { lazy } from "react";
		import { createSignal, Suspense } from "@krate/runtime";
		import { pageUI } from "pageui";
		const Panel = lazy(() => import("../parts/panel").then((m) => ({ default: m.Panel })));
		export default function Page() {
			const [s, setS] = createSignal("");
			return <main>
				<button id="go" onClick={() => setS(pageUI())}>{s()}</button>
				<Suspense fallback={<p>loading</p>}><Panel /></Suspense>
			</main>;
		}
	`)
	page, lazy := buildLazyProject(t, root, false)
	chunk := lazy["Panel"]
	all := page + chunk
	for _, marker := range []string{"marker-corelib-", "marker-pageui-", "marker-chunkui-"} {
		if got := strings.Count(all, marker); got != 1 {
			t.Errorf("%d copies of %s in the page script and its chunk, want 1", got, marker)
		}
		if !strings.Contains(page, marker) {
			t.Errorf("%s should be in the page script, the one bundle that holds corelib", marker)
		}
	}
	if !strings.Contains(chunk, "chunkUI=__krateShared.chunkUI") {
		t.Errorf("expected the chunk to read chunkUI from the page script:\n%s", chunk)
	}
}

// A lazy() component that renders a renderer component (the mechanism of the
// @krate/three Canvas and the @krate/konva Stage): the renderer's scope runs
// in the chunk, after the scope that registers its children, and the engine
// package it mounts with is bundled into the chunk, not the page script.
func TestLazyRendererComponentAndEngineInChunk(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	writeFileRel(t, root, "package.json", `{"name":"lazy-renderer","private":true,"type":"module"}`)
	writeFakePackage(t, root, "fake-engine", `export function mountStage(el, props) { el.dataset.engine = "marker-engine"; return () => {}; }`)
	writeFileRel(t, root, "src/parts/stage.tsx", `
		import { onCleanup, onMount } from "@krate/runtime";
		import { mountStage } from "fake-engine";
		export function Stage(props: { id?: string; children?: unknown }) {
			"use renderer";
			let el: HTMLDivElement | undefined;
			onMount(() => { onCleanup(mountStage(el!, () => props)); });
			return <div ref={el} id={props.id}></div>;
		}
	`)
	writeFileRel(t, root, "src/parts/scene.tsx", `
		import { Stage } from "./stage";
		export function Scene(props: { color: string }) {
			return <section id="wrap"><Stage id="stage"><rect fill={props.color} /></Stage></section>;
		}
	`)
	writeFileRel(t, root, "src/pages/index.tsx", `
		import { lazy } from "react";
		import { createSignal, Suspense } from "@krate/runtime";
		const Scene = lazy(() => import("../parts/scene").then((m) => ({ default: m.Scene })));
		export default function Page() {
			const [color, setColor] = createSignal("red");
			return <main>
				<button id="go" onClick={() => setColor("blue")}>{color()}</button>
				<Suspense fallback={<p>loading</p>}><Scene color={color()} /></Suspense>
			</main>;
		}
	`)
	for _, minify := range []bool{false, true} {
		page, lazy := buildLazyProject(t, root, minify)
		chunk := lazy["Scene"]
		if chunk == "" {
			t.Fatalf("minify=%v: no lazy-Scene chunk; page script:\n%s", minify, page)
		}
		if strings.Contains(page, "marker-engine") || strings.Contains(page, "mountStage") {
			t.Errorf("minify=%v: the engine is in the page script:\n%s", minify, tail(page, 1500))
		}
		if !strings.Contains(chunk, "marker-engine") {
			t.Errorf("minify=%v: the engine is not in the lazy chunk:\n%s", minify, tail(chunk, 1500))
		}
		if minify {
			continue
		}
		children := strings.Index(chunk, "children:()=>[h('rect'")
		mount := strings.LastIndex(chunk, "mountStage(el")
		if children < 0 || mount < children {
			t.Errorf("expected the scope that registers the renderer's children, then the renderer's scope, in the chunk:\n%s", tail(chunk, 1500))
		}
		if !strings.Contains(chunk, "fill:()=>props.color") {
			t.Errorf("expected the scene prop to stay a reactive read of the page signal:\n%s", tail(chunk, 1500))
		}
	}
}

func tail(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return "..." + s[len(s)-n:]
}
