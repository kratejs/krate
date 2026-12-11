package build

import (
	"path/filepath"
	"strings"
	"testing"
)

// esbuild compiles object rest and spread in package code to helpers that
// borrow Object.prototype.hasOwnProperty through .call and probe
// Object.getOwnPropertySymbols, and a helper like omit() copies an object and
// deletes keys inside a callback. A package component built that way (it
// names its rest object `props`) and a page folding omit() render at build
// time, with the attributes a <Script> receives through a spread.
func TestPackageSpreadRestAndDeleteRenderAtBuildTime(t *testing.T) {
	t.Parallel()
	files := map[string]string{
		"node_modules/fake-widgets/package.json": `{"name":"fake-widgets","version":"1.0.0","type":"module","exports":{"./*":"./*"}}`,
		"node_modules/fake-widgets/chunk-helpers.js": `var __defProp = Object.defineProperty;
var __getOwnPropSymbols = Object.getOwnPropertySymbols;
var __hasOwnProp = Object.prototype.hasOwnProperty;
var __propIsEnum = Object.prototype.propertyIsEnumerable;
var __defNormalProp = (obj, key, value) => key in obj ? __defProp(obj, key, { enumerable: true, configurable: true, writable: true, value }) : obj[key] = value;
var __spreadValues = (a, b) => {
  for (var prop in b || (b = {}))
    if (__hasOwnProp.call(b, prop))
      __defNormalProp(a, prop, b[prop]);
  if (__getOwnPropSymbols)
    for (var prop of __getOwnPropSymbols(b)) {
      if (__propIsEnum.call(b, prop))
        __defNormalProp(a, prop, b[prop]);
    }
  return a;
};
var __objRest = (source, exclude) => {
  var target = {};
  for (var prop in source)
    if (__hasOwnProp.call(source, prop) && exclude.indexOf(prop) < 0)
      target[prop] = source[prop];
  if (source != null && __getOwnPropSymbols)
    for (var prop of __getOwnPropSymbols(source)) {
      if (exclude.indexOf(prop) < 0 && __propIsEnum.call(source, prop))
        target[prop] = source[prop];
    }
  return target;
};
export { __objRest, __spreadValues };
`,
		"node_modules/fake-widgets/tracker/index.js": `import { __objRest, __spreadValues } from "../chunk-helpers.js";
import { Script } from "@krate/runtime";
import { jsx } from "react/jsx-runtime";
var attrNames = { siteId: "data-site-id", hostUrl: "data-host-url" };
var Tracker = (_a) => {
  var _b = _a, { src = "/tracker.js" } = _b, props = __objRest(_b, ["src"]);
  const attrs = {};
  Object.entries(attrNames).forEach(([name, attr]) => {
    const value = props[name];
    if (value !== void 0) {
      attrs[attr] = value;
    }
  });
  return /* @__PURE__ */ jsx(Script, __spreadValues({ async: true, src }, attrs));
};
export { Tracker };
`,
		"node_modules/fake-widgets/utils/content.js": `var omit = (obj, keys) => {
  const result = Object.assign({}, obj);
  keys.forEach((key) => {
    delete result[key];
  });
  return result;
};
function coreContent(content) {
  return omit(content, ["body", "_id"]);
}
export { coreContent, omit };
`,
		"src/pages/_layout.tsx": `import { Tracker } from "fake-widgets/tracker/index.js";
export default function Layout({ children }: any) {
  return <div><Tracker siteId="site-1" />{children}</div>;
}
`,
		"src/pages/index.tsx": `import { coreContent } from "fake-widgets/utils/content.js";
const author = { name: "Ada", avatar: "/ada.png", body: "long", _id: "1" };
function Badge(_a: any) {
  const props = { ..._a };
  return <b data-label={props.label}>badge</b>;
}
export default function Page() {
  const c = coreContent(author);
  return <main><img src={c.avatar} alt={c.name} data-keys={Object.keys(c).join(",")} /><Badge label="new" /></main>;
}
`,
	}
	b, root := scProject(t, files)
	out, err := captureBuild(b)
	if err != nil {
		t.Fatalf("BuildAll failed: %v\n%s", err, out)
	}
	html := builtPageHTML(t, filepath.Join(root, "dist"), "")
	for _, want := range []string{
		`<script async src=/tracker.js data-site-id=site-1></script>`,
		`<img src=/ada.png alt=Ada data-keys=name,avatar />`,
		`<b data-label=new>badge</b>`,
	} {
		if !strings.Contains(html, want) {
			t.Errorf("page HTML lacks %q:\n%s", want, html)
		}
	}
}
