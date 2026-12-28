// Compare rendered text across hydration, excluding scripts, styles and hidden nodes.
/* oxlint-disable unicorn/prefer-dom-node-text-content */
// Islands mount in place (Go's browser_island_inplace.mjs, see
// TestBrowserIslandMountInPlace):
//   node inplace.mjs <chromium|firefox|webkit> <base URL>
// Ported: the island chunks held back are the page's island runtime and
// tier entries, the child order checks look through the display:contents
// hosts (<krate-island>, <krate-children>), and the suspended-component
// route (/late/) is skipped with SKIP_LATE.
//
// Checks that islands mount in place:
// the server-rendered children of a client component are never removed from
// the document while it mounts, Chrome reports one largest-contentful-paint
// entry, and the islands work afterwards.
import { createRequire } from "node:module";
import { LIMIT, patient } from "../../../krate-bundler/scripts/live.mjs";

const require = createRequire(new URL("../../../../package.json", import.meta.url));
const { chromium, firefox, webkit } = require("playwright");

// The island registry the checks read (Go's window.__krateIslands), from
// the hosts: a <krate-island> is mounted once it has a handle.
function registry() {
  Object.defineProperty(window, "__krateIslands", {
    configurable: true,
    get() {
      return [...document.querySelectorAll("krate-island")].map((h) => ({
        el: h,
        export: h.getAttribute("data-island"),
        status: h.hasAttribute("data-krate-island-error") ? "error" : h.__krateHandle ? "hydrated" : "loading",
        contains: (x) => x !== h && h.contains(x),
      }));
    },
  });
}

const name = process.argv[2] || "chromium";
const browserType = { chromium, firefox, webkit }[name];
const base = process.argv[3];
const browser = await browserType.launch({ headless: true });
const failures = [];

// Before any page script: every node removed from the document is recorded,
// and the largest-contentful-paint entries where the browser has them.
function watch() {
  window.__removed = [];
  window.__lcp = [];
  const describe = (n) => (n.nodeType === 1 ? "<" + n.localName + (n.id ? "#" + n.id : "") + ">" : n.nodeType === 8 ? "<!--" + n.data.slice(0, 24) + "-->" : JSON.stringify(n.data));
  new MutationObserver((list) => {
    for (const m of list) {
      for (const n of m.removedNodes) {
        // Comments are markers and whitespace text is a placeholder: neither
        // is content.
        if (n.nodeType === 8 || (n.nodeType === 3 && !n.data.trim())) continue;
        window.__removed.push(describe(n) + " from " + describe(m.target));
      }
    }
  }).observe(document, { childList: true, subtree: true });
  try {
    new PerformanceObserver((l) => {
      for (const e of l.getEntries()) window.__lcp.push({ t: Math.round(e.startTime), size: e.size, el: e.element ? describe(e.element) : "" });
    }).observe({ type: "largest-contentful-paint", buffered: true });
  } catch {}
}

// Two frames and a little more, so a paint and its entry are through. The
// timer is for a browser that holds its frames back.
const paints = (page) => page.evaluate(() => new Promise((done) => {
  const late = setTimeout(done, 1500);
  requestAnimationFrame(() => requestAnimationFrame(() => {
    clearTimeout(late);
    setTimeout(done, 300);
  }));
}));

async function waitText(page, label, sel, want) {
  let got = "";
  for (const end = Date.now() + LIMIT; Date.now() < end; ) {
    got = await page.evaluate((sel) => document.querySelector(sel)?.textContent ?? "(missing)", sel);
    if (got === want) return;
    await page.waitForTimeout(50);
  }
  failures.push(`${label}: ${sel} reads ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
}

// check loads a route with the web font and the island chunks held back:
// the page is painted in the fallback font, then the font arrives, then the
// islands mount, and the kept nodes are compared. islands is how many
// islands the page has, keep lists the server-rendered nodes that must
// survive the mount, after runs the interaction checks, and hold runs while
// the islands mount.
async function check(route, islands, keep, after, hold) {
  const context = await browser.newContext({ viewport: { width: 900, height: 700 } });
  const page = patient(await context.newPage());
  const errors = [];
  page.on("pageerror", (e) => errors.push("pageerror: " + e.message));
  page.on("console", (m) => {
    if (m.type() === "error" || /hydrat|mismatch/i.test(m.text())) errors.push("console: " + m.text());
  });
  await page.addInitScript(registry);
  await page.addInitScript(watch);
  let open, swap;
  const gate = new Promise((r) => (open = r));
  const font = new Promise((r) => (swap = r));
  await page.route(/\/assets\/(krate_islands|islands-)[^/]*\.js$/, async (r) => {
    await gate;
    await r.continue();
  });
  // Only where the entries are checked: WebKit draws no frame while a font
  // request is held.
  if (name === "chromium") {
    await page.route(/\.woff2$/, async (r) => {
      await font;
      await r.continue();
    });
  }
  await page.goto(base + route, { waitUntil: "domcontentloaded" });
  await paints(page);
  const first = await page.evaluate(() => window.__lcp.length);
  // The web font changes the size of the text. That alone is no new entry,
  // but text that is taken out of the document and put back afterwards is
  // reported again, at its new size.
  swap();
  await page.waitForFunction(() => document.fonts.status === "loaded" && [...document.fonts].some((f) => f.status === "loaded"), null, { timeout: LIMIT }).catch(() => failures.push(`${route}: the web font did not load`));
  await paints(page);
  const before = await page.evaluate((keep) => {
    window.__kept = keep.map((sel) => document.querySelector(sel));
    window.__text = document.body.innerText;
    return { missing: keep.filter((_, i) => !window.__kept[i]), mounted: (window.__krateIslands || []).filter((i) => i.status !== "loading").length, lcp: window.__lcp.length };
  }, keep);
  if (before.missing.length) failures.push(`${route}: not in the server HTML: ${before.missing.join(", ")}`);
  if (before.mounted) failures.push(`${route}: ${before.mounted} islands mounted before their chunks were let through`);
  open();
  if (hold) await hold(page);
  await page.waitForFunction((n) => (window.__krateIslands || []).filter((i) => i.status === "hydrated").length === n, islands, { timeout: LIMIT }).catch(async () => {
    failures.push(`${route}: islands did not mount: ${await page.evaluate(() => JSON.stringify((window.__krateIslands || []).map((i) => i.export + ":" + i.status)))}`);
  });
  await paints(page);
  const got = await page.evaluate((keep) => ({
    moved: keep.filter((sel, i) => document.querySelector(sel) !== window.__kept[i] || !window.__kept[i]?.isConnected),
    removed: window.__removed,
    lcp: window.__lcp,
    text: document.body.innerText === window.__text,
    markers: [...document.querySelectorAll("*")].flatMap((el) => [...el.childNodes]).filter((n) => n.nodeType === 8 && /^\/?krate-slot:/.test(n.data)).length,
    html: document.documentElement.className,
  }), keep);
  console.log(`${name} ${route} lcp ${JSON.stringify(got.lcp)}`);
  if (got.moved.length) failures.push(`${route}: replaced or disconnected by the mount: ${got.moved.join(", ")}`);
  if (got.removed.length) failures.push(`${route}: removed from the document during the mount: ${got.removed.join("; ")}`);
  if (!got.text) failures.push(`${route}: the visible text changed during the mount`);
  if (got.markers) failures.push(`${route}: ${got.markers} slot markers left in the document`);
  if (got.html !== "day") failures.push(`${route}: <html class> is ${JSON.stringify(got.html)}, want "day"`);
  if (name === "chromium") {
    // A slow runner paints a page that is still arriving more than once.
    const steady = process.platform === "linux";
    if (steady) {
      if (first !== 1 || before.lcp !== 1) failures.push(`${route}: ${first} largest-contentful-paint entries before the web font and ${before.lcp} after it, want 1 and 1`);
      if (got.lcp.length !== 1) failures.push(`${route}: ${got.lcp.length} largest-contentful-paint entries, want 1: ${JSON.stringify(got.lcp)}`);
    } else if (got.lcp.length > before.lcp) {
      failures.push(`${route}: the mount painted again: ${JSON.stringify(got.lcp)}`);
    }
  }
  await after(page);
  const still = await page.evaluate((keep) => keep.filter((sel, i) => document.querySelector(sel) !== window.__kept[i] || !window.__kept[i]?.isConnected), keep);
  if (still.length) failures.push(`${route}: replaced or disconnected by a re-render: ${still.join(", ")}`);
  const removed = await page.evaluate(() => window.__removed);
  if (removed.length !== got.removed.length) failures.push(`${route}: removed from the document by a re-render: ${removed.slice(got.removed.length).join("; ")}`);
  for (const e of errors) failures.push(`${route}: ${e}`);
  await context.close();
}

try {
  // The provider of a package around the page, with a nested island in the
  // page and an island without children. Islands: the provider (with Frame
  // and ModeToggle in its tree), Badge and Counter.
  await check("/", 3, ["#top", "#main", "#hero", "#lead", "#foot", "#badge", "#count", "#toggle"], async (page) => {
    await waitText(page, "nested island", "#badge", "day:0");
    await page.click("#badge");
    await waitText(page, "nested island after a click", "#badge", "day:1");
    await page.click("#count");
    await waitText(page, "island without children after a click", "#count", "count 1");
    await page.click("#toggle");
    await waitText(page, "provider state", "#toggle", "mode night");
    await waitText(page, "context in the nested island", "#badge", "night:1");
    const cls = await page.evaluate(() => document.documentElement.className);
    if (cls !== "night") failures.push(`/: <html class> is ${JSON.stringify(cls)} after the toggle, want "night"`);
    await page.click("#toggle");
    await waitText(page, "provider state after a second toggle", "#toggle", "mode day");
    await waitText(page, "nested island keeps its state", "#badge", "day:1");
  });
  // Children inside an element of the component, between its own nodes of
  // the same tag, starting with text and a nested island. Islands: the
  // provider, Box and Badge.
  await check("/boxed/", 3, ["#box", "#own-a", "#own-b", "#own-c", "#inner", "#lead", "#tail", "#badge", "#toggle"], async (page) => {
    const order = () => page.evaluate(() => {
      // The runtime hides a slot's nodes from childNodes: read the DOM's own.
      const kids = Object.getOwnPropertyDescriptor(Node.prototype, "childNodes").get;
      const flat = (el) => [...kids.call(el)].flatMap((n) => (n.nodeType === 1 && /^krate-(island|children)$/.test(n.localName) ? flat(n) : [n]));
      return flat(document.querySelector("#inner")).filter((n) => n.nodeType !== 8 && !(n.nodeType === 3 && !n.data)).map((n) => (n.nodeType === 1 ? n.id : n.data)).join(",");
    });
    if ((await order()) !== "own-b,loose text,badge,lead,tail,own-c") failures.push("/boxed/: children out of order: " + (await order()));
    await page.click("#own-a");
    await waitText(page, "component state", "#own-a", "own 1");
    await page.click("#badge");
    await waitText(page, "nested island after a click", "#badge", "day:1");
    await page.click("#toggle");
    await waitText(page, "context in the nested island", "#badge", "night:1");
    await page.click("#toggle");
    await waitText(page, "context after a second toggle", "#badge", "day:1");
    if ((await order()) !== "own-b,loose text,badge,lead,tail,own-c") failures.push("/boxed/: children out of order after re-renders: " + (await order()));
  });
  // A component suspends while it hydrates, with the children and a prop of
  // server content (a nested island on its own) below it: they stay where
  // they are meanwhile, the islands in them mount once it is let through,
  // inside the provider's context. Islands: the provider, Late and two
  // Badges.
  if (!process.env.SKIP_LATE) await check("/late/", 4, ["#late", "#late-btn", "#gate", "#lead", "#deep", "#badge", "#aside", "#side", "#toggle"], async (page) => {
    await page.click("#late-btn");
    await waitText(page, "component state", "#late-btn", "late 1");
    await page.click("#badge");
    await waitText(page, "nested island after a click", "#badge", "day:1");
    const gate = await page.evaluate(() => {
      const kids = Object.getOwnPropertyDescriptor(Node.prototype, "childNodes").get;
      const flat = (el) => [...kids.call(el)].filter((n) => n.nodeType === 1).flatMap((n) => (/^krate-(island|children)$/.test(n.localName) ? flat(n) : [n]));
      return flat(document.querySelector("#gate")).map((c) => c.id).join(",");
    });
    if (gate !== "lead,deep,aside") failures.push("/late/: children out of order below the suspended component: " + gate);
    await waitText(page, "island of the server prop", "#aside", "day:0");
    await page.click("#side");
    await waitText(page, "island of the server prop after a click", "#side", "day:1");
    await page.click("#toggle");
    await waitText(page, "context below the suspended component", "#deep", "night:1");
    await waitText(page, "context in the server prop", "#side", "night:1");
    await page.click("#toggle");
  }, async (page) => {
    await page.waitForFunction(() => typeof window.__openLate === "function", null, { timeout: LIMIT }).catch(() => failures.push("/late/: the component never suspended"));
    await paints(page);
    const waiting = await page.evaluate(() => ({
      lead: document.querySelector("#lead") === window.__kept[3] && window.__kept[3].isConnected,
      text: document.body.innerText === window.__text,
      nested: (window.__krateIslands || []).filter((i) => i.export === "Badge" && i.status !== "loading").length,
    }));
    if (!waiting.lead || !waiting.text) failures.push("/late/: the children left the document while the component waited: " + JSON.stringify(waiting));
    if (waiting.nested) failures.push(`/late/: ${waiting.nested} islands below the suspended component mounted before it rendered`);
    await page.evaluate(() => window.__openLate());
  });

  // The first render in the browser leaves out children the server
  // rendered: they go, as server nodes a render does not claim do.
  const context = await browser.newContext();
  const page = patient(await context.newPage());
  await page.addInitScript(registry);
  const errors = [];
  page.on("pageerror", (e) => errors.push("pageerror: " + e.message));
  await page.goto(base + "/skip/");
  await page.waitForFunction(() => (window.__krateIslands || []).filter((i) => i.status === "hydrated").length === 3, null, { timeout: LIMIT }).catch(() => failures.push("/skip/: islands did not mount"));
  await waitText(page, "children the render left out", "#main", "client aclient bkept");
  const left = await page.evaluate(() => [...document.querySelectorAll("#main, #skip")].map((el) => [...el.childNodes].filter((n) => n.nodeType === 3 && !n.data.trim()).length).join(","));
  if (left !== "0,0") failures.push("/skip/: empty text nodes left in #main, #skip: " + left);
  for (const e of errors) failures.push("/skip/: " + e);
  await context.close();
} finally {
  await browser.close();
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
