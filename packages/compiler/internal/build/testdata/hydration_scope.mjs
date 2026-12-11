// Loads a page, records the text of every [data-probe] element (and the
// document title as "title"), clicks each selector given after the browser
// name, and records them again. Prints the result and any page errors as JSON.
import { chromium, firefox, webkit } from "playwright";

const [url, browserName = "chromium", ...clicks] = process.argv.slice(2);
const browser = await { chromium, firefox, webkit }[browserName].launch();
const errors = [];
const probes = (page) =>
  page.evaluate(() => ({
    ...Object.fromEntries([...document.querySelectorAll("[data-probe]")].map((el) => [el.dataset.probe, el.textContent.trim()])),
    title: document.title,
  }));
try {
  const page = await browser.newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error" && !m.text().startsWith("Failed to load resource")) errors.push(m.text());
  });
  await page.goto(url, { waitUntil: "networkidle" });
  const before = await probes(page);
  for (const sel of clicks) {
    await page.click(sel);
  }
  await page.waitForTimeout(200);
  console.log(JSON.stringify({ before, after: await probes(page), errors }));
} finally {
  await browser.close();
}
