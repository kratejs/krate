// Hydrates built pages in happy-dom and reports whether the client adopted
// the server HTML as it is (crates/krate-bundler/tests/hydration_drift.rs).
//
// The HTML comes from krate-ir and the client JS from a separate compiler;
// if they disagree, adoption replaces server nodes with freshly built ones.
// For each page this reports the server elements hydration removed and the
// elements it added under #root (comment markers do not count; portal
// content moving into its container does not either), whether the visible
// text changed, and runtime errors. Then it clicks the page's
// `[data-step]` buttons in order and records, after each, the text of
// `#out` and which `[data-id]` elements are still the server's nodes.
//
// Usage: node hydrate_check.mjs <dist> <page.html>...
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
// Node's own warnings (the dist has no package.json) are not page errors.
process.removeAllListeners("warning");
const { Window } = require("happy-dom");
const dist = path.resolve(process.argv[2]);
const results = {};

// Text nodes in order, a space at element boundaries.
const visibleText = (root) => {
  let s = "";
  const walk = (n) => {
    for (let c = n.firstChild; c; c = c.nextSibling) {
      if (c.nodeType === 3) s += c.data;
      else if (c.nodeType === 1 && c.localName !== "template" && c.localName !== "script") {
        s += " ";
        walk(c);
        s += " ";
      }
    }
  };
  walk(root);
  return s.replace(/\s+/g, " ").trim();
};

for (const page of process.argv.slice(3)) {
  const html = fs.readFileSync(path.join(dist, page), "utf8");
  const window = new Window({ url: "http://localhost/" });
  window.happyDOM.settings.disableJavaScriptFileLoading = true;
  window.happyDOM.settings.handleDisabledFileLoadingAsSuccess = true;
  window.document.write(html);
  const saved = {};
  for (const key of Object.getOwnPropertyNames(window)) {
    if (!(key in globalThis) || ["document", "window", "Node", "Element", "HTMLElement", "Text", "Comment"].includes(key)) {
      try {
        saved[key] = globalThis[key];
        globalThis[key] = window[key];
      } catch {}
    }
  }
  globalThis.window = window;
  globalThis.document = window.document;
  const doc = window.document;
  const root = doc.getElementById("root");
  const errors = [];
  const error = console.error;
  const log = console.log;
  console.error = (...a) => errors.push(a.map(String).join(" "));
  console.log = () => {};
  window.addEventListener("error", (e) => errors.push(String(e.error || e.message)));

  // The server's nodes, and the portal content that will move out.
  const serverElements = new Set(root.querySelectorAll("*"));
  const portalNodes = new Set();
  for (const t of root.querySelectorAll("template[data-krate-portal]")) {
    for (const n of t.content.querySelectorAll("*")) portalNodes.add(n);
    for (const n of t.content.childNodes) portalNodes.add(n);
  }
  const byId = new Map();
  for (const el of root.querySelectorAll("[data-id]")) byId.set(el.getAttribute("data-id"), el);
  for (const t of root.querySelectorAll("template[data-krate-portal]")) {
    for (const el of t.content.querySelectorAll("[data-id]")) byId.set(el.getAttribute("data-id"), el);
  }
  const textBefore = visibleText(root);

  const added = [];
  const removed = [];
  const record = (records) => {
    for (const r of records) {
      for (const n of r.addedNodes) {
        if (n.nodeType === 1 && !serverElements.has(n) && !portalNodes.has(n)) added.push(n.outerHTML.slice(0, 80));
      }
      for (const n of r.removedNodes) {
        if (n.nodeType === 1 && serverElements.has(n) && !(n.localName === "template" && n.hasAttribute("data-krate-portal"))) {
          removed.push(n.outerHTML.slice(0, 80));
        }
      }
    }
  };
  const observer = new window.MutationObserver(record);
  observer.observe(doc.body, { childList: true, subtree: true });

  try {
    const entry = html.match(/data-krate-page="\/([^"]+)"/);
    if (!entry) throw new Error("no page module");
    const mod = await import(pathToFileURL(path.join(dist, entry[1])).href);
    await mod.mount();
    for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
  } catch (e) {
    errors.push(String(e && e.stack ? e.stack.split("\n").slice(0, 3).join(" | ") : e));
  }
  await new Promise((r) => setTimeout(r, 0));
  record(observer.takeRecords());
  const out = {
    added: added.slice(),
    removed: removed.slice(),
    textBefore,
    textAfter: visibleText(root),
    errors,
    steps: [],
  };
  const outText = () => {
    const o = doc.getElementById("out") || root;
    return visibleText(o);
  };
  // A server element is kept when the document still holds that very node
  // (happy-dom's isConnected can be stale for removed subtrees).
  // The [data-id] elements in the document, found by walking it (happy-dom
  // can serve a stale cached query result after removals).
  const tagged = () => {
    const out = [];
    const walk = (n) => {
      for (let c = n.firstChild; c; c = c.nextSibling) {
        if (c.nodeType !== 1) continue;
        if (c.hasAttribute("data-id")) out.push(c);
        walk(c);
      }
    };
    walk(doc.body);
    return out;
  };
  const kept = () => {
    const now = new Set(tagged());
    return [...byId.entries()]
      .filter(([, el]) => now.has(el))
      .map(([id]) => id)
      .sort();
  };
  // The text of every [data-id] element now in the document.
  const ids = () => {
    const o = {};
    for (const el of tagged()) o[el.getAttribute("data-id")] = visibleText(el);
    return o;
  };
  out.initial = { out: outText(), kept: kept(), ids: ids() };
  const steps = [...root.querySelectorAll("[data-step]")].sort((a, b) => Number(a.dataset.step) - Number(b.dataset.step));
  for (const b of steps) {
    added.length = 0;
    removed.length = 0;
    b.dispatchEvent(new window.MouseEvent("click", { bubbles: true }));
    for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
    record(observer.takeRecords());
    out.steps.push({ step: b.dataset.step, out: outText(), kept: kept(), ids: ids(), added: added.slice(), removed: removed.slice() });
  }
  observer.disconnect();
  console.error = error;
  console.log = log;
  results[page] = out;
  await window.happyDOM.abort();
  for (const [k, v] of Object.entries(saved)) {
    try {
      globalThis[k] = v;
    } catch {}
  }
}
console.log(JSON.stringify(results));
process.exit(0);
