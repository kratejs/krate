// A <Link> inside an external (React package) island must navigate without a
// document load (see TestIslandLinkNavigatesClientSideBrowser).
import { chromium, firefox, webkit } from "playwright";
import { waitHydrated } from "./island_helpers.mjs";

const browserType = { chromium, firefox, webkit }[process.argv[2] || "chromium"];
const base = process.argv[3];
const browser = await browserType.launch({ headless: true });
const page = await browser.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.goto(base + "/", { waitUntil: "load" });
await waitHydrated(page, "#go");
const attrs = await page.evaluate(() => ({
  link: document.querySelector("#go").hasAttribute("data-krate-link"),
}));
await page.evaluate(() => { window.__mark = 1; });
await page.click("#go");
await page.waitForFunction(() => location.pathname.replace(/\/$/, "") === "/two", null, { timeout: 10000 });
await page.waitForSelector("h1:has-text('two')");
const soft = await page.evaluate(() => window.__mark === 1);
await browser.close();
const failures = [];
if (!attrs.link) failures.push("the anchor has no data-krate-link");
if (!soft) failures.push("clicking the link loaded a new document");
if (errors.length) failures.push(errors.join("; "));
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("ok");
