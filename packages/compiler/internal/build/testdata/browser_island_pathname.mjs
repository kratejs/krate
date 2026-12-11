// Loads pages whose layout renders a "use client" nav that imports a React
// package and highlights the link of usePathname() (see
// TestReactPackageIslandPathnameBrowser). After hydration exactly the link of
// the page must carry class "active", on prerendered pages and on a dynamic
// page rendered per request.
import { chromium, firefox, webkit } from "playwright";
import { waitHydrated } from "./island_helpers.mjs";

const browserType = { chromium, firefox, webkit }[process.argv[2] || "chromium"];
const base = process.argv[3];
const browser = await browserType.launch({ headless: true });
const failures = [];
const results = {};
for (const path of ["/dash", "/dash/b", "/dash/zz"]) {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(base + path, { waitUntil: "load" });
  await waitHydrated(page, "#pn");
  const seen = await page.evaluate(() => ({
    text: document.querySelector("#pn").textContent,
    active: [...document.querySelectorAll("nav a.active")].map((a) => a.getAttribute("href")),
    navs: document.querySelectorAll("nav").length,
    icons: document.querySelectorAll("nav svg").length,
  }));
  results[path] = seen;
  if (seen.text !== path) failures.push(path + ": pathname reads " + JSON.stringify(seen.text));
  if (seen.active.length !== 1 || seen.active[0] !== path) failures.push(path + ": active links " + JSON.stringify(seen.active));
  if (seen.navs !== 1 || seen.icons !== 1) failures.push(path + ": the island rendered twice: " + JSON.stringify(seen));
  if (errors.length) failures.push(path + ": " + errors.join("; "));
  await page.close();
}
await browser.close();
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log(JSON.stringify(results));
