// Browser smoke test of a built app (crates/krate-bundler/tests).
//
// Usage: node smoke.mjs <plan.json> <out.json>
//
// plan: { root, browser, pages: [{ path, steps }] }. root is a dist
// directory, served over HTTP. Each page is loaded with a probe before its
// scripts that records what hydration changes under #root (elements
// created or removed, attribute values changed, Krate's data-k* aside),
// then its steps run:
//
//   { "click": selector }
//   { "press": key }
//   { "fill": selector, "value": text }
//   { "type": selector, "keys": text }      focus, then type key by key
//   { "text": selector, "is": text }        textContent must equal
//   { "contains": selector, "has": text }   textContent must contain
//   { "count": selector, "is": n }
//   { "eval": expression, "is": json }      page.evaluate result
//   { "wait": selector }
//   { "until": expression }                 wait until it is truthy
//   { "reload": true }
//   { "caught": message, "boundary": boundaryName }
//
// Reported per page: page errors and console errors, the hydration
// changes, the failed steps, and the files the page requested.
import fs from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";
import { LIMIT, arrived, live, patient } from "./live.mjs";

const [planPath, outPath] = process.argv.slice(2);
const plan = JSON.parse(fs.readFileSync(planPath, "utf8"));
const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const pw = createRequire(path.join(repo, "package.json"))("playwright");
const browserType = pw[plan.browser || "chromium"];

const probe = `<script>(() => {
  const root = document.getElementById("root");
  if (!root) return;
  for (const el of root.querySelectorAll("*")) el.__kServer = 1;
  const rec = { created: [], removed: [], attrs: [] };
  const first = new Map();
  const name = (n) => "<" + n.localName + ">";
  const inIsland = (n) => n.parentElement && n.parentElement.closest && n.parentElement.closest("krate-island");
  new MutationObserver((ms) => {
    for (const m of ms) {
      if (inIsland(m.target) || (m.target.localName === "krate-island")) continue;
      if (m.type === "attributes") {
        if (/^data-k/.test(m.attributeName)) continue;
        // The CSS ARIA enhancer (a data-krate-boot script, as in Go) keeps
        // these in sync by design: selection, expansion, roving tabindex
        // and inert in CSS scopes, and dialog labelling.
        const t = m.target, n = m.attributeName;
        if (/^(aria-selected|aria-expanded|tabindex|inert)$/.test(n) && t.closest && t.closest("[data-kz]")) continue;
        // An open modal makes the rest of the page inert (marked data-kinert).
        if (n === "inert" && t.hasAttribute && t.hasAttribute("data-kinert")) continue;
        if (/^aria-(labelledby|describedby)$/.test(n) && /^(alert)?dialog$/.test(t.getAttribute("role") || "")) continue;
        if (n === "id" && t.hasAttribute && t.hasAttribute("data-ka")) continue;
        let a = first.get(m.target);
        if (!a) first.set(m.target, (a = new Map()));
        if (!a.has(m.attributeName)) a.set(m.attributeName, m.oldValue);
        continue;
      }
      for (const n of m.addedNodes) if (n.nodeType === 1 && !n.__kServer) {
        const log = m.target.matches?.('[data-testid="log"]') && n.localName === "li";
        rec.created.push(log ? "log: " + n.textContent : name(n));
      }
      for (const n of m.removedNodes) if (n.nodeType === 1) rec.removed.push(name(n));
    }
  }).observe(root, { subtree: true, childList: true, attributes: true, attributeOldValue: true });
  window.__kAdoption = () => {
    for (const [el, attrs] of first) {
      for (const [n, old] of attrs) {
        const t = el;
        if (old === null && t.closest?.("[data-kz]")) {
          // A tab panel must point back to the tab that controls it.
          if (n === "aria-labelledby" && t.getAttribute("role") === "tabpanel") {
            const tab = document.getElementById(t.getAttribute(n));
            if (tab?.getAttribute("role") === "tab" && tab.getAttribute("aria-controls") === t.id) continue;
          }
          if (n === "data-state") {
            const label = t.matches("[data-ka=t],[data-ka=a]") ? t : Array.from(t.closest("[data-kz]").querySelectorAll("[data-ka=t]")).find(l => l.getAttribute("aria-controls") === t.id);
            const input = label && document.getElementById(label.getAttribute("data-kfor") || label.htmlFor);
            const on = input?.checked || label?.dataset.ka === "a";
            if (label && t.dataset.state === (label.getAttribute("role") === "tab" ? (on ? "active" : "inactive") : (on ? "open" : "closed"))) continue;
            if (t.hasAttribute("data-accordion-item") && t.dataset.state === t.querySelector("[data-ka=t]")?.dataset.state) continue;
          }
          if (n === "style" && t.style.length === 2 && Array.from(t.style).every(k => /^--krate-(accordion|collapsible)-content-(height|width)$/.test(k) && t.style.getPropertyValue(k).endsWith("px"))) continue;
        }
        if (n === "tabindex" && old === null && t.closest?.("[role=toolbar]")) {
          const controls = t.closest("[role=toolbar]").querySelectorAll("button:not(:disabled),a[href],[data-toolbar-item]");
          if (t.tabIndex === (controls[0] === t ? 0 : -1)) continue;
        }
        if (el.getAttribute(n) !== old) rec.attrs.push(name(el) + " " + n + ": " + old + " -> " + el.getAttribute(n));
      }
    }
    return rec;
  };
})();</script>`;

const types = { ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".html": "text/html", ".json": "application/json", ".svg": "image/svg+xml", ".png": "image/png" };

// Serve the fixture API handlers alongside the static build.
const routes = new Map();
for (const [url, file] of Object.entries(plan.api || {})) {
  routes.set(url, (await import(pathToFileURL(file).href)).default);
}
const server = http.createServer((req, res) => {
  const handler = routes.get(req.url);
  if (handler) return handler(req, res);
  // Snapshot synchronous adoption before promises reveal new content.
  if (req.url.startsWith("/assets/") && req.url.endsWith(".js?probe")) {
    res.setHeader("content-type", "text/javascript");
    res.end(`import { mount as run } from ${JSON.stringify(req.url.split("?")[0])};
      export function mount() {
        const dispose = run();
        queueMicrotask(() => { window.__mounted = structuredClone(window.__kAdoption()); });
        return dispose;
      }`);
    return;
  }
  let p = path.join(plan.root, decodeURIComponent(req.url.split("?")[0]));
  if (p.endsWith(path.sep) || p.endsWith("/")) p += "index.html";
  fs.readFile(p, (err, body) => {
    if (err) {
      res.statusCode = 404;
      res.end();
      return;
    }
    const ext = path.extname(p);
    res.setHeader("content-type", types[ext] || "application/octet-stream");
    if (ext === ".html") {
      let html = body.toString("utf8");
      // At the end of the body: the root exists, and module scripts run
      // after it (head scripts of a full document come before the root).
      html = html.replace("</body>", probe + "</body>");
      if (plan.pages.some((pg) => pg.path === req.url && pg.captureMount)) {
        html = html.replace(/data-krate-page="([^"]+)"/, 'data-krate-page="$1?probe"');
      }
      res.end(html);
      return;
    }
    res.end(body);
  });
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;

const browser = await browserType.launch();
const results = {};
for (const pg of plan.pages) {
  const page = patient(await browser.newPage());
  if (pg.holdIdle) await page.addInitScript(() => {
    const q = [];
    window.requestIdleCallback = (fn) => {
      q.push(fn);
      return q.length;
    };
    window.cancelIdleCallback = (id) => {
      if (id >= 1 && id <= q.length) q[id - 1] = null;
    };
    window.releaseIdle = () => {
      const fns = q.splice(0);
      for (const fn of fns) if (fn) fn();
      return fns.length > 0;
    };
  });
  // Nothing is loaded from other sites: a test must pass without them.
  await page.route((url) => url.origin !== base, (route) =>
    route.request().resourceType() === "image"
      ? route.fulfill({ contentType: "image/svg+xml", body: '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>' })
      : route.fulfill({ status: 204 }));
  const rec = { errors: [], failures: [], requests: [] };
  page.on("pageerror", (e) => rec.errors.push(String(e && e.message ? e.message : e)));
  page.on("console", (m) => {
    if (m.type() === "error") {
      const url = m.location().url;
      const resource = url.startsWith(base + "/") && m.text().includes("404 (Not Found)") ? " " + url.slice(base.length) : "";
      rec.errors.push("console: " + m.text() + resource);
    }
  });
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (u.origin === base) rec.requests.push(u.pathname);
  });
  try {
    await page.goto(base + pg.path, { waitUntil: "networkidle" });
    await live(page);
    if (pg.captureMount) await page.waitForFunction(() => window.__mounted, null, { timeout: LIMIT }).catch(() => {});
    await page.waitForTimeout(100);
    const a = await page.evaluate((capture) => capture ? window.__mounted : window.__kAdoption?.(), pg.captureMount);
    if (!a) rec.failures.push("missing adoption snapshot");
    Object.assign(rec, a || {});
    for (const s of pg.steps || []) {
      try {
        if (s.click) await page.click(s.click, { timeout: LIMIT });
        else if (s.press) await page.keyboard.press(s.press);
        else if (s.reload) {
          await page.reload({ waitUntil: "networkidle" });
          await live(page);
        }
        else if (s.caught) {
          const [error, diagnostic] = rec.errors;
          if (error?.split("\n")[0] === "console: Error: " + s.caught &&
              diagnostic?.startsWith("console: The above error occurred in the <") &&
              diagnostic.endsWith("boundary you provided, " + s.boundary + ".")) {
            rec.errors.splice(0, 2);
          } else rec.failures.push("missing caught error in " + s.boundary);
        }
        else if (s.fill) await page.fill(s.fill, s.value, { timeout: LIMIT });
        else if (s.type) {
          await page.click(s.type, { timeout: LIMIT });
          await page.keyboard.type(s.keys, { delay: 20 });
        }
        else if (s.wait) await page.waitForSelector(s.wait, { timeout: LIMIT });
        else if (s.until) await page.waitForFunction(s.until, null, { timeout: LIMIT });
        else if (s.text !== undefined) {
          await page.waitForFunction(([sel, want]) => { const e = document.querySelector(sel); return e && e.textContent === want; }, [s.text, s.is], { timeout: LIMIT }).catch(() => {});
          const got = await page.$eval(s.text, (e) => e.textContent);
          if (got !== s.is) rec.failures.push(`${s.text}: ${JSON.stringify(got)} != ${JSON.stringify(s.is)}`);
        } else if (s.contains !== undefined) {
          await page.waitForFunction(([sel, want]) => { const e = document.querySelector(sel); return e && e.textContent.includes(want); }, [s.contains, s.has], { timeout: LIMIT }).catch(() => {});
          const got = await page.$eval(s.contains, (e) => e.textContent);
          if (!got.includes(s.has)) rec.failures.push(`${s.contains}: ${JSON.stringify(got)} lacks ${JSON.stringify(s.has)}`);
        } else if (s.count !== undefined) {
          await page.waitForFunction(([sel, want]) => document.querySelectorAll(sel).length === want, [s.count, s.is], { timeout: LIMIT }).catch(() => {});
          const n = await page.$$eval(s.count, (e) => e.length);
          if (n !== s.is) rec.failures.push(`count ${s.count}: ${n} != ${s.is}`);
        } else if (s.eval !== undefined) {
          const got = await page.evaluate(s.eval);
          if (JSON.stringify(got) !== JSON.stringify(s.is)) rec.failures.push(`eval ${s.eval}: ${JSON.stringify(got)} != ${JSON.stringify(s.is)}`);
        }
        await page.waitForTimeout(30);
        await arrived(page);
      } catch (e) {
        rec.failures.push(`step ${JSON.stringify(s)}: ${String(e.message || e).split("\n")[0]}`);
      }
    }
  } catch (e) {
    rec.errors.push("load: " + String(e.message || e).split("\n")[0]);
  }
  results[pg.path] = rec;
  await page.close();
}
await browser.close();
server.close();
fs.writeFileSync(outPath, JSON.stringify(results, null, 2));
