// A request-time async page's islands in a browser:
//   node islands.mjs <base URL> <chromium|firefox|webkit>
// prints what it saw as JSON.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);

const browser = await playwright[engine].launch();
const out = { engine, errors: [] };
try {
  const page = await browser.newPage();
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') out.errors.push(m.text());
  });
  // Mark the server's elements before the page's modules run.
  await page.addInitScript(() => {
    document.addEventListener('readystatechange', () => {
      if (document.readyState !== 'interactive') return;
      for (const el of document.querySelectorAll('krate-island *')) el.__kServer = 1;
    });
  });
  await page.goto(`${base}/live/`, { waitUntil: 'load' });
  out.ssr = await page.evaluate(() => document.querySelectorAll('krate-island[data-ssr]').length);
  await page.click('#stepper');
  await page.waitForFunction(() => document.querySelector('#stepper')?.textContent === 'step 8', null, { timeout: 5000 }).catch(() => {});
  out.stepper = await page.textContent('#stepper');
  out.kept = await page.evaluate(() => ['#stepper', '#badge'].every((s) => document.querySelector(s)?.__kServer === 1));
  out.badge = await page.textContent('#badge');
  // The Krate island hydrates its server markup; its server children keep
  // their nodes and the island in them its state across a fold.
  await page.click('#count');
  await page.waitForFunction(() => document.querySelector('#count')?.textContent === 'count 8', null, { timeout: 5000 }).catch(() => {});
  out.count = await page.textContent('#count');
  await page.click('#inner');
  await page.click('#inner');
  await page.click('#fold');
  await page.click('#fold');
  await page.waitForSelector('#inner');
  out.inner = await page.textContent('#inner');
  out.kept = out.kept && (await page.evaluate(() => ['#count', '#note', '#inner'].every((s) => document.querySelector(s)?.__kServer === 1)));
} finally {
  await browser.close();
}
console.log(JSON.stringify(out));
