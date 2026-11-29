package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// Precompiled package code the build renders reads its own module: a layout
// renders a package component (it has no hooks, so it compiles like the
// project's own) whose markup tests `var isProduction = process.env.NODE_ENV
// === "production"` and passes props through esbuild's spread helpers, and a
// page folds the result of a package helper into its HTML, as the server
// renders both in Next.js. Before, the package's module constants were left
// out (KR8352 "unresolved identifier isProduction") and its helper calls
// were computed in the browser only.
func TestPackageModulesRenderAtBuildTime(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"node_modules/fake-widgets/package.json": `{"name":"fake-widgets","version":"1.0.0","type":"module","exports":{"./*":"./*"}}`,
		"node_modules/fake-widgets/chunk-helpers.js": `var __defProp = Object.defineProperty;
var __spreadValues = (a, b) => { for (var prop in b || (b = {})) a[prop] = b[prop]; return a; };
var __spreadProps = (a, b) => Object.assign(a, b);
export { __spreadValues, __spreadProps };
`,
		"node_modules/fake-widgets/shell/index.js": `import { __spreadValues, __spreadProps } from "../chunk-helpers.js";
import { jsxs, Fragment, jsx } from "react/jsx-runtime";
var isProduction = process.env.NODE_ENV === "production";
var Tag = (props) => jsx("span", __spreadProps(__spreadValues({}, props), { "data-shell": "on" }));
var Shell = ({ shellConfig }) => {
  return /* @__PURE__ */ jsxs(Fragment, { children: [
    isProduction && shellConfig.tag && /* @__PURE__ */ jsx(Tag, __spreadValues({}, shellConfig.tag)),
    /* @__PURE__ */ jsx("i", { children: "tail" })
  ] });
};
export { Shell };
`,
		"node_modules/fake-widgets/utils/rows.js": `var isProduction = process.env.NODE_ENV === "production";
var label = (row) => row.name + (isProduction ? "" : " (dev)");
function loadRows(rows) {
  return [{ title: label(rows[0]) }];
}
export { loadRows };
`,
		"src/pages/_layout.tsx": `import { Shell } from "fake-widgets/shell/index.js";
export default function Layout({ children }: any) {
  return <div><Shell shellConfig={{ tag: { id: "tag", children: "prod" } }} />{children}</div>;
}
`,
		"src/pages/index.tsx": `import { loadRows } from "fake-widgets/utils/rows.js";
export default function Page() {
  const rows = loadRows([{ name: "Widget" }]);
  return <main><h1>{rows[0].title}</h1></main>;
}
`,
	}
	b, root := scProject(t, files)
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	html := builtPageHTML(t, filepath.Join(root, "dist"), "")
	for _, want := range []string{`<span id=tag data-shell=on>prod</span><i>tail</i>`, `<h1>Widget</h1>`} {
		if !strings.Contains(html, want) {
			t.Errorf("page HTML lacks %q:\n%s", want, html)
		}
	}
}

// A dependency's module constants fold at build time only: the page script
// gets them from the bundled package. Declaring its own copy for a handler or
// a top-level setup call (three's extend({ OrbitControls })) shadowed the
// import with an object whose members (package functions) are not in scope,
// so three.js pages failed with "generateUUID is not defined".
func TestPackageModuleConstantsStayInPackage(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"node_modules/fake-math/package.json": `{"name":"fake-math","version":"1.0.0","type":"module","main":"./index.js"}`,
		"node_modules/fake-math/index.js": `function makeId() { return "id-" + Math.floor(Math.random() * 1e6); }
var DEG = Math.PI / 180;
var MathKit = { DEG, makeId };
class Widget { constructor() { this.id = makeId(); } }
var registry = {};
function register(items) { Object.assign(registry, items); }
export { MathKit, Widget, makeId, register };
`,
		"src/pages/index.tsx": `import { MathKit, Widget, register } from "fake-math";
import { useState } from "react";
register({ MathKit, Widget });
export default function Page() {
  const [id, setId] = useState("none");
  return <main><button onClick={() => setId(MathKit.makeId() + new Widget().id + MathKit.DEG)}>{id}</button></main>;
}
`,
	}
	b, root := scProject(t, files)
	b.Cfg.Minify = false
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	js := builtPageJS(t, filepath.Join(root, "dist"), "")
	// The page's own code starts where it binds the vendored imports.
	at := strings.Index(js, `__krateVendor["MathKit"]`)
	if at < 0 {
		t.Fatalf("page script does not import MathKit from the vendor bundle:\n%s", js)
	}
	page := js[at:]
	for _, bad := range []string{"var MathKit", "var Widget", "var DEG"} {
		if strings.Contains(page, bad) {
			t.Errorf("page script declares the package binding (%q), shadowing the bundled package:\n%s", bad, js)
		}
	}
}

// A component's own bindings are not a package's: radix's focus-guards
// module has `var count = 0`, and a page component with `const [count,
// setCount] = useState(0)` got a `var count=0` beside it, a SyntaxError that
// stopped every island on the page from hydrating.
func TestPackageModuleConstantsDoNotCollideWithComponentLocals(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"node_modules/fake-guards/package.json": `{"name":"fake-guards","version":"1.0.0","type":"module","main":"./index.js"}`,
		"node_modules/fake-guards/index.js": `"use client";
var count = 0;
function nextLabel(given) { count++; return given || "w" + count; }
export { nextLabel };
`,
		"src/pages/index.tsx": `import { nextLabel } from "fake-guards";
import { useState } from "react";
export default function Page() {
  const [count, setCount] = useState(0);
  return <main><button onClick={() => setCount(count + 1)}>{count}</button><i>{nextLabel("x")}</i></main>;
}
`,
	}
	b, root := scProject(t, files)
	b.Cfg.Minify = false
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	js := builtPageJS(t, filepath.Join(root, "dist"), "")
	at := strings.Index(js, `__krateVendor["nextLabel"]`)
	if at < 0 {
		t.Fatalf("page script does not import nextLabel from the vendor bundle:\n%s", js)
	}
	if strings.Contains(js[at:], "var count") {
		t.Errorf("page script declares the package's count beside the component's signal:\n%s", js)
	}
	if !strings.Contains(js, "createSignal(0") {
		t.Errorf("page script lacks the component's count signal:\n%s", js)
	}
}
