// Drives the @krate/scroll fixture built by TestBrowserScroll: a root
// <SmoothScroll> in the /k layout (Krate pages, one with snapping) and
// lenis/react code in a Preact island (/island). Checks smooth multi-frame
// wheel scrolling that settles, scrollTo with an offset, a hash link, a
// data-lenis-prevent inner scroller, stop/start, soft navigation to the top
// and back to the saved position through the persisting instance, and
// snapping to sections.
import { chromium, firefox, webkit } from "playwright";

const browserType = { chromium, firefox, webkit }[process.argv[2] || "chromium"];
const base = process.argv[3];
const browser = await browserType.launch({ headless: true });
const failures = [];
let step = "";

async function run(name, url, fn) {
  const page = await browser.newPage({ viewport: { width: 900, height: 700 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() !== "error") return;
    // WebKit refuses <link rel="prefetch"> over http; this server has no https.
    if (m.text() === "Prefetch request denied: URL must be secure (HTTPS)") return;
    errors.push(`${m.type()}: ${m.text()}`);
  });
  try {
    await page.goto(`${base}${url}`, { waitUntil: "load" });
    const out = await fn(page);
    if (out !== true) failures.push(`${name}: ${out}`);
    if (errors.length) failures.push(`${name}: console: ${errors.join(" | ")}`);
  } catch (e) {
    failures.push(`${name}: ${String(e).slice(0, 500)} while waiting for ${step} (console: ${errors.join(" | ") || "none"})`);
  }
  await page.close();
}

const until = (p, fn, arg) => {
  step = fn.toString().slice(0, 160) + (arg === undefined ? "" : ` (${JSON.stringify(arg)})`);
  return p.waitForFunction(fn, arg, { timeout: 10000 });
};

// Sample window.scrollY every frame until the instance settles; returns the
// distinct values seen and whether lenis-smooth was on <html>.
async function sampleWhile(p, action) {
  await p.evaluate(() => {
    window.__samples = [];
    window.__smoothSeen = false;
    const tick = () => {
      window.__samples.push(window.scrollY);
      if (document.documentElement.classList.contains("lenis-smooth")) window.__smoothSeen = true;
      if (window.__sampling) requestAnimationFrame(tick);
    };
    window.__sampling = true;
    requestAnimationFrame(tick);
  });
  await action();
  await p.waitForTimeout(100);
  await until(p, () => window.__lenis && !window.__lenis.isScrolling);
  return p.evaluate(() => {
    window.__sampling = false;
    return { distinct: new Set(window.__samples).size, smooth: window.__smoothSeen, y: window.scrollY };
  });
}

const top = (p, sel) => p.evaluate((s) => Math.round(document.querySelector(s).getBoundingClientRect().top + window.scrollY), sel);
const jump = (p, y) => p.evaluate((v) => window.__lenis.scrollTo(v, { immediate: true, force: true }), y);
const near = (a, b) => Math.abs(a - b) <= 1;

// The shared checks of a page with a root instance (Krate page or island).
async function common(p, label) {
  await until(p, () => window.__lenis && document.documentElement.classList.contains("lenis"));
  await p.mouse.move(450, 450);
  // Wheel: smooth over many frames, settles on the wheel distance.
  const w = await sampleWhile(p, () => p.mouse.wheel(0, 400));
  if (w.distinct < 5 || !w.smooth) return `${label}: wheel did not scroll smoothly (${JSON.stringify(w)})`;
  if (!near(w.y, 400)) return `${label}: wheel settled at ${w.y}, want 400`;
  // scrollTo('#s2', { offset: -50 }).
  const s2 = await top(p, "#s2");
  const t = await sampleWhile(p, () => p.click("#to-s2"));
  if (!near(t.y, s2 - 50) || t.distinct < 3) return `${label}: scrollTo offset at ${t.y}, want ${s2 - 50} (${JSON.stringify(t)})`;
  // A same-page hash link scrolls smoothly (anchors) and updates the URL.
  await jump(p, 0);
  const s3 = await top(p, "#s3");
  const h = await sampleWhile(p, () => p.click("#hash-link"));
  if (!near(h.y, s3) || h.distinct < 3) return `${label}: hash link at ${h.y}, want ${s3} (${JSON.stringify(h)})`;
  if (!p.url().endsWith("#s3")) return `${label}: hash link url ${p.url()}`;
  // data-lenis-prevent: the inner scroller scrolls natively, the page stays.
  await jump(p, 0);
  const box = await p.locator("#inner").boundingBox();
  await p.mouse.move(box.x + 50, box.y + 50);
  await p.mouse.wheel(0, 300);
  await until(p, () => document.querySelector("#inner").scrollTop > 0);
  await p.waitForTimeout(300);
  const y0 = await p.evaluate(() => window.scrollY);
  if (y0 !== 0) return `${label}: the page scrolled (${y0}) under data-lenis-prevent`;
  // stop/start.
  await p.mouse.move(450, 600);
  await p.click("#stop");
  await until(p, () => document.documentElement.classList.contains("lenis-stopped") && window.__lenis.isStopped);
  await p.mouse.move(450, 450);
  await p.mouse.wheel(0, 300);
  await p.waitForTimeout(300);
  if ((await p.evaluate(() => window.scrollY)) !== 0) return `${label}: scrolled while stopped`;
  await p.mouse.move(450, 600);
  await p.click("#start");
  await until(p, () => !document.documentElement.classList.contains("lenis-stopped"));
  await p.mouse.move(450, 450);
  const r = await sampleWhile(p, () => p.mouse.wheel(0, 200));
  if (!near(r.y, 200)) return `${label}: after start the wheel settled at ${r.y}`;
  return true;
}

await run("krate page", "/k", async (p) => {
  const c = await common(p, "krate");
  if (c !== true) return c;
  if ((await p.textContent("#stopped")) !== "false") return `status signal stopped=${await p.textContent("#stopped")}`;
  // Soft navigation: the layout's instance persists, the new page starts at
  // the top and the instance measured it. (A fresh load: the native hash
  // entry above has no router state to restore.)
  await p.goto(`${base}/k`, { waitUntil: "load" });
  await until(p, () => window.__lenis);
  await jump(p, 600);
  await p.evaluate(() => (window.__first = window.__lenis));
  await p.click("#to-other");
  await until(p, () => document.querySelector("#title")?.textContent === "other");
  await until(p, () => window.scrollY === 0);
  const nav = await p.evaluate(() => ({
    cls: document.documentElement.className,
    has: !!window.__lenis,
    same: window.__first === window.__lenis,
    mounts: window.__mounts,
    limit: window.__lenis?.limit,
    want: document.documentElement.scrollHeight - window.innerHeight,
  }));
  if (!nav.same || nav.mounts !== 1) return `the root instance did not persist (${JSON.stringify(nav)})`;
  if (!near(nav.limit, nav.want)) return `limit ${nav.limit} not measured after navigation (want ${nav.want})`;
  await jump(p, 1500);
  await p.goBack();
  await until(p, () => document.querySelector("#title")?.textContent === "home");
  await until(p, () => window.scrollY === 600);
  if ((await p.evaluate(() => window.__lenis.targetScroll)) !== 600) return "the instance is out of step after back";
  await p.goForward();
  await until(p, () => document.querySelector("#title")?.textContent === "other");
  await until(p, () => window.scrollY === 1500);
  // Snapping on another soft-navigated page.
  await p.click("#to-snap");
  await until(p, () => document.querySelector("#title")?.textContent === "snap");
  await until(p, () => window.scrollY === 0);
  const s2 = await top(p, "#s2");
  await p.mouse.move(450, 450);
  await p.mouse.wheel(0, Math.round(s2 * 0.7));
  await until(p, (want) => Math.abs(window.scrollY - want) <= 1 && !window.__lenis.isScrolling, s2);
  return true;
});

await run("preact island", "/island", async (p) => {
  const c = await common(p, "island");
  if (c !== true) return c;
  if ((await p.textContent("#scrolling")) !== "false") return `island status ${await p.textContent("#scrolling")}`;
  return true;
});

await browser.close();
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("scroll browser checks passed");
