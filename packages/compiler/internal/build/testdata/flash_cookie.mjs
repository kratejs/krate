// A native (no-JS) post leaves the action's result in an HttpOnly sealed
// cookie; the server renders it into the next page and the browser never gets
// a cookie it can read.
import { chromium, firefox, webkit } from "playwright";

const [base, browserName = "chromium"] = process.argv.slice(2);
const browser = await { chromium, firefox, webkit }[browserName].launch();
const result = {};
const errors = [];
const SECRET = "S3cretPassw0rd";
try {
  // Without JavaScript: the redirect lands on a page that shows the result.
  const plain = await browser.newContext({ javaScriptEnabled: false });
  const p1 = await plain.newPage();
  await p1.goto(base + "/");
  const action = await p1.getAttribute("#f", "action");
  await p1.fill("#name", "ada");
  await p1.fill("#pass", SECRET);
  const posted = p1.waitForResponse((r) => r.request().method() === "POST");
  await Promise.all([p1.waitForNavigation(), p1.click("button")]);
  const post = await posted;
  const setCookie = (await post.allHeaders())["set-cookie"] || "";
  result.setCookie = setCookie.split(";").map((s) => s.trim()).filter((s, i) => i > 0);
  result.cookieHasSecret = setCookie.includes(SECRET) || setCookie.includes(Buffer.from(SECRET).toString("base64"));
  result.noJsText = ((await p1.locator(".krate-flash p").allTextContents())[0]) || "";
  result.noticeShown = (await p1.locator(".krate-flash").count()) > 0;
  result.noJsPassInNotice = ((await p1.locator(".krate-flash").allTextContents()).join(" ")).includes(SECRET);
  result.jarAfter = (await plain.cookies()).map((c) => c.name);
  await plain.close();

  // With JavaScript: the cookie is never script-readable and the hydrated form
  // starts from the state the server put in the page.
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base + "/");
  await page.waitForSelector("#f");
  await page.evaluate(
    async ([action, pass]) => {
      await fetch(action, { method: "POST", redirect: "manual", headers: { "content-type": "application/x-www-form-urlencoded" }, body: new URLSearchParams({ name: "ada", password: pass }) });
    },
    [action, SECRET],
  );
  result.jsReadable = await page.evaluate(() => document.cookie);
  result.jarHasFlash = (await ctx.cookies()).some((c) => c.name === "krate_flash" && c.httpOnly);
  await page.goto(base + "/");
  await page.waitForFunction(() => document.querySelector("#error")?.textContent === "Wrong name or password", null, { timeout: 8000 });
  await page.waitForTimeout(500);
  result.hydrated = {
    error: await page.textContent("#error"),
    name: await page.inputValue("#name"),
    noticeLeft: await page.locator(".krate-flash").count(),
    cookieAfter: await page.evaluate(() => document.cookie),
  };
  result.jarCleared = !(await ctx.cookies()).some((c) => c.name === "krate_flash");
  result.errors = errors;
  console.log(JSON.stringify(result));
} catch (e) {
  console.log(JSON.stringify({ failed: String(e.message).split("\n")[0], result, errors }));
  process.exitCode = 1;
} finally {
  await browser.close();
}
