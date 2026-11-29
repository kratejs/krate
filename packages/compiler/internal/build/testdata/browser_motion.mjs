// Drives the @krate/motion fixture built by TestBrowserMotion: the same
// motion/react component compiled into a Krate page (/) and running as a
// Preact island on a server-rendered page (/island), plus Krate-native code
// on signals (/signals). Checks the server-rendered initial state, fade/slide
// in on load, animate from state, whileHover/whileTap, variants with stagger,
// AnimatePresence exits (conditional and keyed list), drag with constraints,
// a layout animation, a layoutId shared transition and a scroll-linked
// transform, and that no React runtime loads.
import { chromium, firefox, webkit } from "playwright";

const browserType = { chromium, firefox, webkit }[process.argv[2] || "chromium"];
const base = process.argv[3];
const only = process.argv[4];
const browser = await browserType.launch({ headless: true });
const failures = [];
let step = "";

async function run(name, url, fn) {
  const page = await browser.newPage({ viewport: { width: 900, height: 700 } });
  const errors = [];
  const scripts = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(`${m.type()}: ${m.text()}`);
  });
  page.on("response", (r) => {
    if (r.request().resourceType() === "script") scripts.push(r.url());
  });
  try {
    await page.goto(`${base}${url}`, { waitUntil: "load" });
    const out = await fn(page, scripts);
    if (out !== true) failures.push(`${name}: ${out}`);
    if (errors.length) failures.push(`${name}: console: ${errors.join(" | ")}`);
  } catch (e) {
    failures.push(`${name}: ${String(e).slice(0, 400)} while waiting for ${step} (log: ${await page.evaluate(() => (window.__log || []).join(" ")).catch(() => "")}; console: ${errors.join(" | ") || "none"})`);
  }
  await page.close();
}

const until = (p, fn, arg) => {
  step = fn.toString().slice(0, 160) + (arg === undefined ? "" : ` (${JSON.stringify(arg)})`);
  return p.waitForFunction(fn, arg, { timeout: 10000 });
};
const style = (p, sel, prop) => p.$eval(sel, (el, prop) => el.style[prop], prop);
const computed = (p, sel, prop) => p.$eval(sel, (el, prop) => getComputedStyle(el)[prop], prop);
const box = (p, sel) => p.$eval(sel, (el) => { const r = el.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; });
const translateX = (t) => {
  const m = /translateX\((-?[\d.]+)px\)/.exec(t || "");
  return m ? parseFloat(m[1]) : 0;
};

// The server HTML is the initial state: no motion props as attributes.
async function serverChecks(url) {
  const html = await (await fetch(`${base}${url}`)).text();
  if (!/id="?fade"?[^>]*style="?opacity:0;transform:translateY\(40px\)/.test(html)) return `the fade element is not rendered in its initial state: ${html.slice(html.indexOf("fade") - 200, html.indexOf("fade") + 200)}`;
  if (/\s(initial|animate|whilehover|variants)=/i.test(html)) return "motion props rendered as attributes";
  if (!/<li[^>]*(class="?stagger"?[^>]*style="?opacity:0;transform:translateX\(-30px\)|style="?opacity:0;transform:translateX\(-30px\);?"?[^>]*class="?stagger)/.test(html)) return "the stagger items do not start in their inherited hidden variant";
  return true;
}

async function showcaseChecks(p) {
  // Fade and slide in on load.
  await until(p, () => getComputedStyle(document.querySelector("#fade")).opacity === "1" && document.querySelector("#fade").style.transform === "none");
  // Variants with stagger: the items finish in order.
  await until(p, () => {
    const o = [...document.querySelectorAll(".stagger")].map((li) => Number(getComputedStyle(li).opacity));
    window.__stagger ??= [];
    window.__stagger.push(o.join(","));
    return o.every((v) => v === 1);
  });
  const staggered = await p.evaluate(() => window.__stagger.some((s) => { const [a, , c] = s.split(",").map(Number); return a > c; }) || window.__stagger.length === 1);
  if (!staggered) return "the stagger items did not animate in order";
  // Animate from state.
  await p.click("#move");
  await until(p, () => /translateX\(120px\)/.test(document.querySelector("#slide").style.transform));
  await until(p, () => (window.__log || []).includes("slide"));
  await p.click("#move");
  await until(p, () => document.querySelector("#slide").style.transform === "none");
  // whileHover and whileTap.
  await p.hover("#press");
  await until(p, () => document.querySelector("#press").style.transform === "scale(1.2)");
  const b = await box(p, "#press");
  await p.mouse.move(b.x + b.w / 2, b.y + b.h / 2);
  await p.mouse.down();
  await until(p, () => document.querySelector("#press").style.transform === "scale(0.8)");
  await p.mouse.up();
  await until(p, () => document.querySelector("#press").style.transform === "scale(1.2)");
  await p.mouse.move(800, 600);
  await until(p, () => document.querySelector("#press").style.transform === "none");
  // AnimatePresence: a conditional child stays while it fades out.
  await p.click("#toggle");
  await until(p, () => { const el = document.querySelector("#note"); return el && Number(getComputedStyle(el).opacity) < 0.9 && Number(getComputedStyle(el).opacity) > 0; });
  await until(p, () => !document.querySelector("#note") && (window.__log || []).includes("exited"));
  await p.click("#toggle");
  await until(p, () => { const el = document.querySelector("#note"); return el && getComputedStyle(el).opacity === "1"; });
  // A keyed list row leaves with its exit animation; the others stay.
  await p.click("#drop");
  await until(p, () => { const el = document.querySelector("#row-a"); return el && Number(getComputedStyle(el).opacity) < 0.9; });
  await until(p, () => !document.querySelector("#row-a"));
  if (!(await p.$("#row-b")) || !(await p.$("#row-c"))) return "the other rows were removed";
  // Drag with a ref constraint: the knob stays inside the area. (The
  // pointer stays in the viewport: browsers report no page position outside.)
  await p.evaluate(() => document.querySelector("#area").scrollIntoView({ block: "center" }));
  const area = await box(p, "#area");
  const k = await box(p, "#knob");
  await p.mouse.move(k.x + 10, k.y + 10);
  await p.mouse.down();
  await p.mouse.move(k.x + 500, k.y + 150, { steps: 12 });
  await p.mouse.up();
  await until(p, () => /translateX\(260px\)/.test(document.querySelector("#knob").style.transform) && /translateY\(80px\)/.test(document.querySelector("#knob").style.transform));
  const k2 = await box(p, "#knob");
  if (k2.x + k2.w > area.x + area.w + 0.5 || k2.y + k2.h > area.y + area.h + 0.5) return `the knob left its constraints: ${JSON.stringify({ k2, area })}`;
  // A layout animation: the bar grows through a scale transform.
  await p.click("#grow");
  await until(p, () => /scale\(/.test(document.querySelector("#bar").style.transform));
  await until(p, () => document.querySelector("#bar").getBoundingClientRect().width > 299 && !/scale\(/.test(document.querySelector("#bar").style.transform));
  // A layoutId shared transition: the underline travels between the tabs.
  const u1 = await box(p, "#underline");
  await p.click("#tab-two");
  await until(p, (x0) => { const u = document.querySelector("#underline"); const x = u.getBoundingClientRect().x; return x > x0 + 20 && /translate3d/.test(u.style.transform); }, u1.x);
  const t2 = await box(p, "#tab-two");
  await until(p, (tx) => { const u = document.querySelector("#underline"); return Math.abs(u.getBoundingClientRect().x - tx) < 12 && !/translate3d/.test(u.style.transform); }, t2.x);
  // A scroll-linked transform.
  await p.evaluate(() => window.scrollTo(0, (document.documentElement.scrollHeight - innerHeight) / 2));
  await until(p, () => { const m = /scaleX\(([\d.]+)\)/.exec(document.querySelector("#progress").style.transform); return m && Number(m[1]) > 0.4 && Number(m[1]) < 0.6; });
  await p.evaluate(() => window.scrollTo(0, 0));
  await until(p, () => { const t = document.querySelector("#progress").style.transform; const m = /scaleX\(([\d.]+)\)/.exec(t); return t === "none" || (m && Number(m[1]) < 0.1); });
  return true;
}

async function signalChecks(p) {
  await until(p, () => document.querySelector("#box").style.transform === "none" || document.querySelector("#box").style.transform === "");
  await p.click("#inc");
  await until(p, () => /translateX\(50px\)/.test(document.querySelector("#box").style.transform) && getComputedStyle(document.querySelector("#box")).opacity === "0.5");
  await until(p, () => document.querySelector("#wide").style.width === "60px");
  await p.click("#nudge");
  await until(p, () => document.querySelector("#x").textContent === "10");
  await p.click("#remove");
  await until(p, () => { const el = document.querySelector("#item-3"); return el && Number(getComputedStyle(el).opacity) < 0.9; });
  await until(p, () => !document.querySelector("#item-3"));
  return true;
}

try {
  if (!only || only === "page") {
    await run("krate page", "/", async (p, scripts) => {
      const server = await serverChecks("/");
      if (server !== true) return server;
      const react = scripts.filter((u) => /\/isr-|react-dom|react\.production|preact/.test(u));
      if (react.length) return `a Krate page loaded React or Preact: ${react.join(", ")}`;
      return showcaseChecks(p);
    });
  }
  if (!only || only === "signals") {
    await run("krate signals", "/signals", (p) => signalChecks(p));
  }
  if (!only || only === "island") {
    await run("preact island", "/island", async (p, scripts) => {
      const server = await serverChecks("/island");
      if (server !== true) return server;
      const out = await showcaseChecks(p);
      const react = scripts.filter((u) => /\/isr-|react-dom|react\.production/.test(u));
      if (react.length) return `React runtime loaded: ${react.join(", ")}`;
      return out;
    });
  }
} finally {
  await browser.close();
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("motion browser checks passed");
