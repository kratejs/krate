// An external island that renders <Image> and calls `new Image()` must reach
// the DOM constructor (see TestIslandDOMImageConstructorBrowser).
import { chromium, firefox, webkit } from "playwright";

const browserType = { chromium, firefox, webkit }[process.argv[2] || "chromium"];
const base = process.argv[3];
const browser = await browserType.launch({ headless: true });
const page = await browser.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
await page.goto(base + "/", { waitUntil: "load" });
await page.waitForFunction(() => document.querySelector("#msg") && document.querySelector("#msg").textContent !== "waiting", null, { timeout: 15000 }).catch(() => {});
const seen = await page.evaluate(() => ({
  msg: document.querySelector("#msg") && document.querySelector("#msg").textContent,
  body: document.body.textContent,
  imgs: document.querySelectorAll("img").length,
}));
await browser.close();
const failures = [];
if (seen.msg !== "constructor ok") failures.push("island state: " + JSON.stringify(seen));
if (seen.imgs !== 1) failures.push("expected the <Image> to render one img: " + JSON.stringify(seen));
if (errors.length) failures.push(errors.join("; "));
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("ok");
