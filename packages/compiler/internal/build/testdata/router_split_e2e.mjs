// The router loads as its own chunk after the page settles. Checks the page
// before and after it, that a visitor who acts first is not stranded, and
// that a failed chunk leaves a working site. Every wait is a condition wait.
import { chromium, firefox, webkit } from "playwright";

const base = process.argv[2];
const browserName = process.argv[3] || "chromium";
const browserType = { chromium, firefox, webkit }[browserName];
if (!base || !browserType) {
  console.error("usage: router_split_e2e.mjs <base-url> [chromium|firefox|webkit]");
  process.exit(2);
}

const failures = [];
const log = [];
function check(cond, msg) {
  if (!cond) failures.push(msg);
  else log.push("ok: " + msg);
}
const routerStarted = () => !!globalThis[Symbol.for("krate.router")];

const browser = await browserType.launch();
try {
  // 1. Left alone, the page loads the router chunk by itself, then navigates softly.
  {
    const page = await browser.newPage();
    const errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    const routerRequests = [];
    page.on("request", (r) => {
      if (/\/chunks\/router\.[^/]+\.js$/.test(r.url())) routerRequests.push(r.url());
    });
    await page.goto(base + "/");
    await page.waitForFunction(routerStarted, null, { timeout: 15000 });
    check(routerRequests.length === 1, "the router chunk is requested once (" + routerRequests.length + ")");
    check((await page.locator("#path").textContent()) === "/", "usePathname shows / before navigating");
    await page.evaluate(() => (window.__spaMarker = 1));
    await page.click("nav a[href='/about/'], nav a[href='/about']");
    await page.waitForSelector("#about");
    check(await page.evaluate(() => window.__spaMarker === 1), "no full page load: the router navigated softly");
    await page.waitForFunction(() => document.querySelector("#path").textContent === "/about");
    check(true, "usePathname follows the soft navigation");
    await page.goBack();
    await page.waitForSelector("#home");
    await page.waitForFunction(() => document.querySelector("#path").textContent === "/");
    check(await page.evaluate(() => window.__spaMarker === 1), "back stays in the document");
    check(errors.length === 0, "no page errors: " + errors.join("; "));
    await page.close();
  }

  // 2. The first interaction asks for the router before the idle callback would.
  {
    const page = await browser.newPage();
    let requested = false;
    page.on("request", (r) => {
      if (/\/chunks\/router\.[^/]+\.js$/.test(r.url())) requested = true;
    });
    // Hold the idle path back so only an interaction can load the chunk.
    await page.addInitScript(() => {
      // A cursor resting where the page appears makes the browser send a
      // mouseover, which would count as the first interaction.
      window.addEventListener("mouseover", (e) => e.stopImmediatePropagation(), true);
      window.requestIdleCallback = () => 0;
      const orig = window.setTimeout;
      window.setTimeout = (fn, ms, ...rest) => (ms === 200 ? 0 : orig(fn, ms, ...rest));
    });
    await page.goto(base + "/");
    await page.waitForLoadState("load");
    await page.waitForTimeout(300);
    check(!requested, "an idle page does not load the router while idle callbacks never run");
    await page.click("#home h1");
    await page.waitForFunction(routerStarted, null, { timeout: 15000 });
    check(requested, "the first interaction loads the router chunk");
    await page.close();
  }

  // 3. A click before the router is there is a normal page load.
  {
    const page = await browser.newPage();
    const errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    await page.route(/\/chunks\/router\.[^/]+\.js$/, (route) => route.abort());
    await page.goto(base + "/");
    await page.evaluate(() => (window.__spaMarker = 1));
    await page.click("nav a[href='/about/'], nav a[href='/about']");
    await page.waitForSelector("#about");
    check(await page.evaluate(() => window.__spaMarker === undefined), "without the router chunk a link click loads the page");
    await page.waitForFunction(() => document.querySelector("#path").textContent === "/about");
    check(true, "usePathname is right on the loaded page");
    check(!(await page.evaluate(routerStarted)), "the router never started");
    check(errors.length === 0, "no page errors without the chunk: " + errors.join("; "));
    await page.close();
  }
} finally {
  await browser.close();
}

for (const line of log) console.log(line);
if (failures.length) {
  for (const f of failures) console.error("FAIL: " + f);
  process.exit(1);
}
