// Checks that hydration adopts the server markup (tests/browser_differential.rs).
//
// Usage: node adoption.mjs <plan.json> <out.json>
//
// plan: { root, pages: [path under root] }. Each page is served with a probe
// before its app.js that marks every server-rendered node under #root and
// records the mutations hydration makes. Reported per page: the elements
// hydration created or removed and the attributes whose value it changed
// (Krate's own data-k* attributes aside; writing the same value is not a
// change), plus page errors. Text nodes may be split (adjacent server text
// is one node, the client binds each part), so they are not reported;
// comments are hydration markers.
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";

const [planPath, outPath] = process.argv.slice(2);
const plan = JSON.parse(fs.readFileSync(planPath, "utf8"));
const repo = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../../..");
const { chromium } = createRequire(path.join(repo, "package.json"))("playwright");

const probe = `<script>(() => {
  const root = document.getElementById("root");
  for (const el of root.querySelectorAll("*")) el.__kServer = 1;
  const rec = { created: [], removed: [], attrs: [] };
  const input = root.querySelector("[data-preserve]");
  if (input) input.value = "typed before hydration";
  const first = new Map();
  const name = (n) => "<" + n.localName + ">";
  new MutationObserver((ms) => {
    for (const m of ms) {
      if (m.type === "attributes") {
        if (/^data-k/.test(m.attributeName)) continue;
        let a = first.get(m.target);
        if (!a) first.set(m.target, (a = new Map()));
        if (!a.has(m.attributeName)) a.set(m.attributeName, m.oldValue);
        continue;
      }
      for (const n of m.addedNodes) if (n.nodeType === 1 && !n.__kServer) rec.created.push(name(n));
      for (const n of m.removedNodes) if (n.nodeType === 1) rec.removed.push(name(n));
    }
  }).observe(root, { subtree: true, childList: true, attributes: true, attributeOldValue: true });
  window.__kAdoption = () => {
    if (input && (input !== root.querySelector("[data-preserve]") || input.value !== "typed before hydration")) rec.attrs.push("lost input identity or value");
    for (const [el, attrs] of first) {
      for (const [n, old] of attrs) {
        if (el.getAttribute(n) !== old) rec.attrs.push(name(el) + " " + n + ": " + old + " -> " + el.getAttribute(n));
      }
    }
    return rec;
  };
})();</script>`;

const server = http.createServer((req, res) => {
  let p = path.join(plan.root, decodeURIComponent(req.url.split("?")[0]));
  if (p.endsWith("/")) p += "index.html";
  fs.readFile(p, (err, body) => {
    if (err) {
      res.statusCode = 404;
      res.end();
      return;
    }
    if (p.endsWith(".html")) body = body.toString().replace('<script src="./app.js">', probe + '<script src="./app.js">');
    res.setHeader("content-type", p.endsWith(".js") ? "text/javascript" : "text/html");
    res.end(body);
  });
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;
const browser = await chromium.launch();
const out = {};
try {
  for (const page of plan.pages) {
    const tab = await browser.newPage();
    const errors = [];
    tab.on("pageerror", (e) => errors.push(e.message));
    await tab.goto(`${base}/${page}/`);
    // Hydration is synchronous in app.js; effects settle in a task or two.
    await tab.waitForTimeout(100);
    const rec = await tab.evaluate(() => (window.__kAdoption ? window.__kAdoption() : null));
    out[page] = { ...(rec || { created: [], removed: [], attrs: [] }), errors, probed: rec !== null };
    await tab.close();
  }
} finally {
  await browser.close();
  server.close();
}
fs.writeFileSync(outPath, JSON.stringify(out, null, 1));
