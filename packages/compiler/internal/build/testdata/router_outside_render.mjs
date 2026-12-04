// Reads the migrated next/router fields outside render and a dependency's
// next/navigation usePathname in React-model islands. Prints JSON on the last line.
import { chromium, firefox, webkit } from "playwright";
import { waitHydrated } from "./island_helpers.mjs";

const [base, browserName = "chromium"] = process.argv.slice(2);
const browser = await { chromium, firefox, webkit }[browserName].launch();
const errors = [];
try {
  const page = await browser.newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(m.text());
  });
  await page.goto(base + "/?x=1");
  await waitHydrated(page);
  await page.waitForFunction(() => document.querySelector("#msg")?.textContent !== "init");
  const msg = await page.textContent("#msg");
  const path1 = await page.textContent("#dep");
  await page.click("#go");
  await page.waitForFunction(() => document.querySelector("#dep")?.textContent === "dep=/other");
  // The deps-array effect runs after paint; wait for it, then give a looping
  // effect time to show itself.
  await page.waitForFunction(() => document.querySelector("#stable")?.textContent !== "effects=0");
  await page.waitForTimeout(500);
  const stable = await page.textContent("#stable");
  console.log(JSON.stringify({ msg, path1, stable, errors }));
} finally {
  await browser.close();
}
