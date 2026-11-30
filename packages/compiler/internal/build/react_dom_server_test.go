package build

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/evanw/esbuild/pkg/api"
)

// react-dom in server code: createPortal renders nothing (a portal is not
// part of the server HTML) and the APIs React 19 removed import fine, both in
// a page server bundle and in the generateStaticParams bootstrap; only a call
// fails, with KR8001.
func TestReactDOMExportsInServerBundles(t *testing.T) {
	t.Parallel()
	_, cfg := externalsProjectPrep(t, map[string]string{
		"node_modules/fake-legacy/package.json": `{"name":"fake-legacy","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"*","react-dom":"*"}}`,
		// react resolves first, as in react-resize-detector: both map to
		// the same compat module, and react-dom must keep its own facade.
		"node_modules/fake-legacy/index.js": `import * as React from "react";
import { findDOMNode } from "react-dom";
export const slugs = ["a"];
export function legacyNode(x) { return [React.version, findDOMNode(x)]; }`,
		"src/lib/portal.ts": `import { createPortal, findDOMNode } from "react-dom";
export function portalInfo() {
  let removed = "";
  try { findDOMNode(null); } catch (e) { removed = String((e as Error).message).slice(0, 8); }
  return String(createPortal("x", null)) + "|" + removed;
}`,
		"src/pages/[slug].tsx": `import { slugs } from "fake-legacy";
import { portalInfo } from "../lib/portal";
export async function generateStaticParams() { return slugs.map((slug) => ({ slug })); }
export default async function Row({ params }: any) { return <p id="info">{params.slug}:{portalInfo()}</p>; }`,
	}, "", nil, func(root string) { withPreact(t, root) })
	data, err := os.ReadFile(filepath.Join(cfg.OutDir, "a", "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(data), "a:null|[KR8001]") {
		t.Errorf("unexpected render:\n%s", data)
	}
}

// In a Preact bundle, a module importing useFormStatus from react-dom gets
// the extras even when another module imported react-dom without them first
// (esbuild keeps one module per path, so the first importer decided). b.ts
// is only found once a.ts has resolved react-dom.
func TestReactDOMExtrasPerImporter(t *testing.T) {
	t.Parallel()
	root := t.TempDir()
	withPreact(t, root)
	writeProjectFile(t, root, "node_modules/@krate/runtime/package.json", `{"name":"@krate/runtime","version":"0.0.0","type":"module","exports":{"./react-compat":"./rc.js","./hints":"./hints.js"}}`)
	writeProjectFile(t, root, "node_modules/@krate/runtime/rc.js", "export function createReactCompatExtras() { return { useFormStatus: () => 'status-mark', useFormState: null, requestFormReset: null }; }\n")
	writeProjectFile(t, root, "node_modules/@krate/runtime/hints.js", "export function preload() {}\nexport function preinit() {}\nexport function preconnect() {}\nexport function prefetchDNS() {}\nexport function preloadModule() {}\nexport function preinitModule() {}\n")
	writeProjectFile(t, root, "src/entry.ts", "import { a, b } from './a';\nconsole.log(a, b());\n")
	writeProjectFile(t, root, "src/a.ts", "import { createPortal } from 'react-dom';\nexport { b } from './b';\nexport const a = typeof createPortal;\n")
	writeProjectFile(t, root, "src/b.ts", "import { useFormStatus } from 'react-dom';\nexport const b = () => useFormStatus();\n")
	res := api.Build(api.BuildOptions{
		AbsWorkingDir: root,
		EntryPoints:   []string{filepath.Join(root, "src", "entry.ts")},
		Bundle:        true,
		Write:         false,
		Format:        api.FormatESModule,
		Outdir:        filepath.Join(root, "out"),
		LogLevel:      api.LogLevelSilent,
		Plugins:       []api.Plugin{reactDOMHintsPlugin(root)},
	})
	if len(res.Errors) > 0 || len(res.OutputFiles) != 1 {
		t.Fatalf("build: %v", res.Errors)
	}
	if out := string(res.OutputFiles[0].Contents); !strings.Contains(out, "status-mark") {
		t.Errorf("useFormStatus is not the compat extra:\n%s", out)
	}
}
