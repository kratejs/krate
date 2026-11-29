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
