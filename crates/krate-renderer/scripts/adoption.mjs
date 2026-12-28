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
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const [planPath, outPath] = process.argv.slice(2);
const plan = JSON.parse(fs.readFileSync(planPath, "utf8"));
const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const { chromium } = createRequire(path.join(repo, "package.json"))("playwright");

const probe = `<script>(() => {
  window.__log = [];
  // A fallback stays for at least 300 ms, then its content rightly replaces it.
  // How long the probe takes must not decide whether it sees that: until the
  // last snapshot the clock of the page stands, and long timers wait.
  const started = performance.now();
  performance.now = () => started;
  const later = window.setTimeout.bind(window);
  window.setTimeout = (run, ms, ...args) => (ms >= 250 ? 0 : later(run, ms, ...args));
  window.__kSettled = () => new Promise((done) => later(() => done(window.__kAdoption(true)), 100));
  const root = document.getElementById("root");
  for (const el of root.querySelectorAll("*")) el.__kServer = 1;
  // Portal templates are inert envelopes. Keep the original element references
  // so replacing their contents with identical markup still fails adoption.
  const portals = new Map();
  for (const t of root.querySelectorAll("template[data-krate-portal]")) {
    const container = document.querySelector(t.getAttribute("data-krate-portal-target") || "body");
    const elements = Array.from(t.content.querySelectorAll("*"), (el) => {
      el.__kServer = 1;
      return [el, el.parentElement || container];
    });
    portals.set(t, { parent: t.parentNode, elements });
  }
  const rec = { created: [], removed: [], attrs: [] };
  const inputs = new Map();
  for (const input of root.querySelectorAll('[data-preserve],input:not([type]),input[type=text],input[type=search],textarea,select:not([multiple])')) {
    if (input.disabled || input.readOnly || input.localName === "select" && !input.options.length) continue;
    const value = input.localName === "select" ? input.options[(input.selectedIndex + 1) % input.options.length].value : "typed before hydration";
    input.value = value;
    inputs.set(input, value);
  }
  const first = new Map();
  const name = (n) => "<" + n.localName + ">";
  const record = (ms) => {
    for (const m of ms) {
      if (m.type === "attributes") {
        if (/^data-k/.test(m.attributeName)) continue;
        let a = first.get(m.target);
        if (!a) first.set(m.target, (a = new Map()));
        if (!a.has(m.attributeName)) a.set(m.attributeName, m.oldValue);
        continue;
      }
      for (const n of m.addedNodes) if (n.nodeType === 1 && !n.__kServer) rec.created.push(name(n));
      for (const n of m.removedNodes) {
        if (n.nodeType !== 1) continue;
        const portal = portals.get(n);
        if (portal && !portal.anchor && m.target === portal.parent && m.removedNodes.length === 1 &&
            m.addedNodes.length === 1 && m.addedNodes[0].nodeType === Node.COMMENT_NODE) {
          portal.anchor = m.addedNodes[0];
          continue;
        }
        rec.removed.push(name(n) + (n.localName === "li" ? n.textContent : ""));
      }
    }
  };
  const observer = new MutationObserver(record);
  const options = { subtree: true, childList: true, attributes: true, attributeOldValue: true };
  observer.observe(root, options);
  observer.observe(document.head, options);
  for (const t of portals.keys()) {
    for (const el of t.content.children) observer.observe(el, options);
  }
  window.__kAdoption = (settled = false) => {
    record(observer.takeRecords());
    if (settled) observer.disconnect();
    const snapshot = { created: [...rec.created], removed: [...rec.removed], attrs: [] };
    for (const [t, portal] of portals) {
      if (t.isConnected || portal.anchor?.parentNode !== portal.parent) snapshot.attrs.push("lost portal anchor");
      for (const [el, parent] of portal.elements) {
        if (!el.isConnected || el.parentNode !== parent) snapshot.attrs.push("lost portal " + name(el) + " identity or parent");
      }
    }
    for (const [input, value] of inputs) {
      if (!root.contains(input) || input.value !== value) snapshot.attrs.push("lost " + name(input) + " identity or value");
    }
    for (const [el, attrs] of first) {
      for (const [n, old] of attrs) {
        if (el.getAttribute(n) !== old) snapshot.attrs.push(name(el) + " " + n + ": " + old + " -> " + el.getAttribute(n));
      }
    }
    return snapshot;
  };
})();</script>`;

const server = http.createServer((req, res) => {
  let url = decodeURIComponent(req.url.split("?")[0]);
  if (url.endsWith("/")) url += "index.html";
  const p = path.join(plan.root, url);
  fs.readFile(p, (err, body) => {
    if (err) {
      res.statusCode = 404;
      res.end();
      return;
    }
    if (url.endsWith("/app.js")) body = body.toString() + "\nwindow.__adopted = window.__kAdoption();";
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
    const diagnostics = [];
    tab.on("pageerror", (e) => errors.push(e.message));
    tab.on("console", (m) => {
      if (m.type() === "error") diagnostics.push(m.text());
    });
    for (let tries = 1; ; tries++) {
      try {
        await tab.goto(`${base}/${page}/`);
        break;
      } catch (e) {
        // Windows frees the buffers of closed connections late.
        if (tries === 5 || !String(e).includes("ERR_NO_BUFFER_SPACE")) throw e;
        await tab.waitForTimeout(2000 * tries);
        errors.length = diagnostics.length = 0;
      }
    }
    // Hydration is synchronous in app.js; effects settle in a task or two.
    const snapshots = await tab.evaluate(async () => ({
      synchronous: window.__adopted,
      settled: await window.__kSettled?.(),
    }));
    out[page] = { ...snapshots, errors, diagnostics };
    await tab.close();
  }
} finally {
  await browser.close();
  server.close();
}
fs.writeFileSync(outPath, JSON.stringify(out, null, 1));
