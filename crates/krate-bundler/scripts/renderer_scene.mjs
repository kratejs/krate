// Hydrates a built page in happy-dom whose @renderer Canvas stores its
// children thunk on globalThis.__sceneChildren (crates/krate-bundler/tests/
// renderer.rs), then evaluates the thunk with a renderer's `h` installed and
// prints what it built, as a renderer would see it.
//
// Usage: node renderer_scene.mjs <dist> [page.html]
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { Window } = require("happy-dom");
const dist = path.resolve(process.argv[2]);
const html = fs.readFileSync(path.join(dist, process.argv[3] || "index.html"), "utf8");
const window = new Window({ url: "http://localhost/" });
// Scripts are imported below, not run by happy-dom.
window.happyDOM.settings.disableJavaScriptFileLoading = true;
window.happyDOM.settings.handleDisabledFileLoadingAsSuccess = true;
window.document.write(html);
for (const key of Object.getOwnPropertyNames(window)) {
  if (!(key in globalThis)) {
    try {
      globalThis[key] = window[key];
    } catch {}
  }
}
globalThis.window = window;
globalThis.document = window.document;
const errors = [];
const log = console.error;
console.error = (...a) => errors.push(a.map(String).join(" "));
window.addEventListener("error", (e) => errors.push(String(e.error || e.message)));

// The boot script imports the page module by its URL; Node imports the
// file and mounts it the same way.
const entry = html.match(/data-krate-page="\/([^"]+)"/);
if (!entry) throw new Error("no page module");
const out = console.log;
console.log = () => {};
const page = await import(pathToFileURL(path.join(dist, entry[1])).href);
await page.mount();
for (let i = 0; i < 20 && !globalThis.__sceneChildren; i++) await new Promise((r) => setTimeout(r, 10));

// As @krate/three's and @krate/konva's `h`: a component gets its children
// as the children prop.
const sceneH = (type, props, ...kids) => {
  if (typeof type !== "function") return { type, props: props || {}, children: kids };
  const p = props || {};
  if (kids.length > 0) p.children = kids.length === 1 ? kids[0] : kids;
  return { component: type.name || "anonymous", type, props: p };
};
// A context used as a provider element, as the renderers detect it.
const providedContext = (t) => t.__kctxOf || (t.$$typeof === Symbol.for("krate.context") ? t : null);
// A descriptor as a list: [type, ...children]; a component is expanded
// once (rendered with the scene's `h`), a function child is a region, a
// krateList its rows.
function describe(v, depth = 0) {
  if (v == null || typeof v === "boolean") return null;
  if (Array.isArray(v)) return v.map((x) => describe(x, depth)).filter((x) => x !== null);
  if (typeof v === "function") return { region: describe(v(), depth) };
  if (v.__ka === 1 && typeof v.render === "function") {
    const items = v.items();
    return { list: items.map((it, i) => describe(v.mode === 1 ? v.render(() => it, () => i) : v.render(it, i), depth)) };
  }
  if (v.component && providedContext(v.type)) {
    const d = Object.getOwnPropertyDescriptor(v.props, "value");
    return ["provider", d && d.get ? "getter" : "value", ...[describe(v.props.children, depth)].flat()];
  }
  if (v.component) {
    if (depth > 2) return ["component:" + v.component];
    return ["component:" + v.component, describe(v.type(v.props), depth + 1)];
  }
  if (!v.props) return ["not a scene node: " + Object.prototype.toString.call(v)];
  const props = {};
  for (const k of Object.keys(v.props)) {
    const d = Object.getOwnPropertyDescriptor(v.props, k);
    const x = d.get ? "getter" : d.value;
    props[k] = typeof x === "function" ? (x.length === 0 && !/^on[A-Z]/.test(k) ? "thunk" : "fn") : x === "getter" ? "getter" : JSON.stringify(x);
  }
  return [v.type, props, ...describe(v.children, depth)];
}
let scene = null;
if (globalThis.__sceneChildren) {
  const prev = globalThis.h;
  globalThis.h = sceneH;
  try {
    scene = describe(globalThis.__sceneChildren());
  } finally {
    globalThis.h = prev;
  }
}
console.error = log;
console.log = out;
const root = window.document.getElementById("root");
console.log(
  JSON.stringify({
    scene,
    kctx: globalThis.__sceneChildren ? globalThis.__sceneChildren.__kctx?.length ?? 0 : null,
    canvas: !!root.querySelector("canvas"),
    mesh: !!root.querySelector("mesh"),
    errors,
  }),
);
await window.happyDOM.abort();
process.exit(0);
