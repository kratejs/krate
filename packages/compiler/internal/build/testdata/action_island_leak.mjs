// Submits the forms of islands that bundle project modules for Preact (they
// render a React package component): an imported action, an action prop and
// an inline action each reach the server.
import { chromium, firefox, webkit } from "playwright";

const [base, browserName = "chromium"] = process.argv.slice(2);
const browser = await { chromium, firefox, webkit }[browserName].launch();
const errors = [];
const result = {};
let pageRef;
try {
  const page = (pageRef = await browser.newPage());
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  for (const id of ["import", "prop", "ns"]) {
    await page.goto(base + "/" + id + "/");
    await page.waitForSelector(`[data-krate-island-hydrated] #${id}-go`, { timeout: 8000 });
    await page.fill(`form:has(#${id}-go) input`, "ada-" + id);
    await page.click(`#${id}-go`);
    await page.waitForSelector(`#${id}-status`, { timeout: 8000 });
    result[id] = await page.textContent(`#${id}-status`);
  }
  for (const path of ["inlinepage", "inline"]) {
    await page.goto(base + "/" + path + "/");
    await page.waitForSelector("[data-krate-island-hydrated] #inline-go", { timeout: 8000 });
    await page.click("#inline-go");
    await page.waitForSelector("#done", { timeout: 8000 });
    const u = new URL(page.url());
    result[path] = u.pathname + u.search;
  }
  result.errors = errors;
  console.log(JSON.stringify(result));
} catch (e) {
  console.log(JSON.stringify({ failed: String(e.message).split("\n")[0], result, errors, url: pageRef && pageRef.url() }));
  process.exitCode = 1;
} finally {
  await browser.close();
}
