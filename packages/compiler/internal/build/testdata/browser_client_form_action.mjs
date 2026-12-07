// A client page rendered per request must send <form action> as the server
// action's URL, so the form posts with and without JavaScript (see
// TestClientPageFormActionRenderedPerRequestBrowser).
import { chromium, firefox, webkit } from "playwright";

const browserType = { chromium, firefox, webkit }[process.argv[2] || "chromium"];
const base = process.argv[3];
const browser = await browserType.launch({ headless: true });
const failures = [];
const html = await (await fetch(base + "/")).text();
const form = (html.match(/<form\b[^>]*>/) || [""])[0];
if (!/\baction="?\/__krate\/action\//.test(form)) failures.push("the server's HTML has no action on the form: " + form);
for (const js of [true, false]) {
  const ctx = await browser.newContext({ javaScriptEnabled: js });
  const page = await ctx.newPage();
  await page.goto(base + "/", { waitUntil: "load" });
  if (js) await page.waitForTimeout(500);
  await page.click("#send");
  await page.waitForURL(/\/dest\/?\?from=go/, { timeout: 10000 }).catch(() => {});
  const url = new URL(page.url());
  if (!/^\/dest\/?$/.test(url.pathname) || url.search !== "?from=go") failures.push("js=" + js + ": submitting went to " + page.url());
  await ctx.close();
}
await browser.close();
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("ok");
