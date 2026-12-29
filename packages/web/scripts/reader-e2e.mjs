// Run against the local preview after building packages/web.
import assert from "node:assert/strict";
import { chromium, firefox } from "playwright";

const base = process.env.DOCS_URL || "http://localhost:3000";
const browser = await (process.argv.includes("--firefox") ? firefox : chromium).launch();
try {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  page.setDefaultTimeout(6000);
  const open = async path => {
    await page.goto(base + path, { waitUntil: "domcontentloaded" });
    await page.waitForSelector(".reader-menu");
  };
  const pickCustomSelect = async (label, value) => {
    const trigger = page.locator(`button.reader-select-trigger[aria-label="${label}"]`).first();
    await trigger.click();
    await trigger.locator("..").getByRole("option", { name: value, exact: true }).click();
  };

  await open("/docs/");
  assert.equal(await page.locator(".reader-cards li").count(), 4);
  assert.equal(await page.locator(".reader-version").count(), 0);
  await page.locator(".reader-menu summary").click();
  const raw = await page.getByText("View Markdown", { exact: true }).getAttribute("href");
  const markdown = await page.request.get(new URL(raw, base).href);
  assert.ok(markdown.ok());
  assert.match(await markdown.text(), /Build for the web/);
  await page.keyboard.press("Escape");

  await pickCustomSelect("Package manager", "pnpm");
  assert.match(await page.locator("pre code").first().textContent(), /pnpm dlx create-krate-app/);
  await pickCustomSelect("Example syntax", "Krate");

  // SPA navigation via sidebar link must preserve Wide, Page, and code-block controls.
  await page.locator('.sidebar-nav a[href="/docs/installation/"]').click();
  await page.waitForURL("**/docs/installation/");
  await page.locator(".reader-tools .reader-width").waitFor();
  await page.locator(".reader-tools .reader-menu summary").waitFor();
  assert.equal(await page.locator(".reader-tools .reader-width").count(), 1);
  assert.equal(await page.locator(".reader-tools .reader-menu").count(), 1);
  assert.match(await page.locator("pre code").first().textContent(), /pnpm dlx create-krate-app/);

  await open("/docs/first-page/");
  assert.equal(
    await page.locator('button.reader-select-trigger[aria-label="Example syntax"]').first().getAttribute("data-value"),
    "Krate",
  );
  assert.match(await page.locator("pre code").first().textContent(), /createSignal/);
  assert.ok((await page.locator("pre code span.kr").count()) > 0, "Krate code block retains syntax highlighting");
  assert.equal(await page.locator(".reader-output").count(), 0);
  await page.getByRole("button", { name: "Finished a book", exact: true }).click();
  assert.equal(await page.locator(".reader-preview output").textContent(), "1");

  await open("/docs/native/");
  assert.match(await page.locator("pre code").first().textContent(), /pnpm dlx @krate\/core@alpha/);
  await page.keyboard.press("Control+k");
  await page.locator(".krate-docs-search-input").fill("clipboard");
  await page.locator(".krate-docs-search-item").first().waitFor();
  assert.match(await page.locator(".krate-docs-search-item").first().textContent(), /Native/);
  await page.keyboard.press("Escape");

  await open("/docs/core-concepts/reactivity/");
  const slider = page.getByLabel("Signal value");
  await slider.press("ArrowRight");
  await page.locator(".reader-preview output").filter({ hasText: "double() = 8" }).waitFor();
  await page.getByRole("button", { name: "Show bindings" }).click();
  await page.locator(".reader-bindings .reader-caption").waitFor();

  await open("/docs/reference/diagnostics/");
  await page.locator(".reader-filter").fill("KR7215");
  await page.locator(".reader-results a").first().click();
  assert.equal(new URL(page.url()).hash, "#kr7215");

  await page.setViewportSize({ width: 390, height: 844 });
  for (const path of ["/docs/", "/docs/native/", "/docs/first-page/", "/docs/guides/benchmarks/"]) {
    await open(path);
    assert.ok(await page.evaluate(() => document.body.scrollWidth <= innerWidth), path);
  }

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(base + "/");
  await page.locator(".examples summary").click();
  await page.getByText("SSR requests/s", { exact: true }).click();
  await page.locator(".bc-table:visible").getByText(/TSX \/ Opon/).waitFor();
  assert.deepEqual(errors, []);
  console.log("Reader, examples, search, mobile widths and SSR chart passed.");
} finally {
  await browser.close();
}
