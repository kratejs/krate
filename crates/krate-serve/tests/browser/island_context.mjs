// Go's browser_island_context.mjs (TestBrowserIslandContextFromLayoutProvider):
//   node island_context.mjs <chromium|firefox|webkit> <base URL>
// Client components nested in the server children of a layout's client
// provider see its context: a
// Preact and a real-React island both open a Radix Tooltip under the layout's
// TooltipProvider and follow a counter context the provider owns.
import { createRequire } from "node:module";
import { LIMIT, patient } from "../../../krate-bundler/scripts/live.mjs";

const require = createRequire(new URL("../../../../package.json", import.meta.url));
const { chromium, firefox, webkit } = require("playwright");

// The island host around sel has mounted.
async function waitHydrated(page, sel) {
  await page.waitForFunction((sel) => {
    const el = document.querySelector(sel);
    const host = el && el.closest("krate-island");
    return !!(host && host.__krateHandle);
  }, sel, { timeout: LIMIT });
}

const browserType = { chromium, firefox, webkit }[process.argv[2] || "chromium"];
const base = process.argv[3];
const browser = await browserType.launch({ headless: true });
const failures = [];
try {
  const page = patient(await (await browser.newContext()).newPage());
  const errors = [];
  page.on("pageerror", (e) => errors.push("pageerror: " + e.message));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push("console: " + m.text());
  });
  page.on("response", (r) => {
    if (r.status() >= 400) errors.push("HTTP " + r.status() + " " + r.url());
  });
  page.on("requestfailed", (r) => errors.push("request failed: " + r.url()));
  await page.goto(base + "/");
  for (const id of ["#preact-n", "#real-n"]) {
    try {
      await waitHydrated(page, id);
    } catch {
      failures.push(id + " did not hydrate");
    }
  }
  for (const id of ["preact", "real"]) {
    try {
      await page.hover("#" + id + "-trigger");
      await page.waitForSelector("#" + id + "-content", { state: "visible" });
    } catch {
      failures.push("the " + id + " tooltip did not open on hover");
    }
    // Dismiss it and wait out Radix's skip-delay window (as a user would), so
    // the next tooltip opens on its own.
    await page.keyboard.press("Escape");
    await page.mouse.move(0, 0, { steps: 8 });
    await page.waitForSelector("#" + id + "-content", { state: "detached" }).catch(() => failures.push("the " + id + " tooltip did not close"));
    await page.waitForTimeout(600);
  }
  const counts = () => page.evaluate(() => [
    document.querySelector("#bump")?.textContent,
    document.querySelector("#preact-n")?.textContent,
    document.querySelector("#real-n")?.textContent,
  ]);
  const before = await counts();
  if (before.join("|") !== "bump 0|0|0") failures.push("initial context values: " + before.join("|"));
  await page.click("#bump");
  try {
    await page.waitForFunction(
      () => document.querySelector("#preact-n")?.textContent === "1" && document.querySelector("#real-n")?.textContent === "1",
      null,
    );
  } catch {
    failures.push("the context update did not reach the nested islands: " + (await counts()).join("|"));
  }
  // Not in Go's script: a swap that keeps the layout's provider ends the old
  // page's islands in its slot. The new page's entry must not start them.
  const tier = () => page.evaluate(() => JSON.parse(document.querySelector("#tally")?.closest("krate-island").dataset.krateCap || "{}").t);
  const go = (url, sel) => page.evaluate((u) => {
    window.__sameDocument = true;
    return globalThis[Symbol.for("krate.router")].push(u);
  }, url).then(() => page.waitForSelector(sel));
  await page.goto(base + "/tally/");
  await waitHydrated(page, "#tally");
  if ((await tier()) !== "krate") failures.push("the tally is not a Krate island: " + (await tier()));
  await go("/", "#preact-n");
  await waitHydrated(page, "#preact-n");
  await page.waitForTimeout(200);
  if (!(await page.evaluate(() => window.__sameDocument))) failures.push("the navigation loaded a new document");
  await go("/tally/", "#tally");
  await waitHydrated(page, "#tally");
  await page.click("#tally");
  const tally = await page.textContent("#tally");
  if (tally !== "tally 1") failures.push("the island of the page swapped in again: " + tally);
  if (errors.length) failures.push(errors.join("\n"));
} finally {
  await browser.close();
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("ok");
