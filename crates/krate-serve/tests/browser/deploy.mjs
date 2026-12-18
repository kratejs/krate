// Hydration of a page served by the portable server:
//   node deploy.mjs <base URL> <chromium|firefox|webkit>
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
  await page.goto(`${base}/stream/`, { waitUntil: 'load' });
  await page.waitForSelector('#slow', { state: 'attached' });
  out.fallbackGone = await page.evaluate(() => !document.querySelector('#fallback'));
  const fast = await page.textContent('#fast');
  await page.click('#inc');
  await page.waitForFunction(() => document.querySelector('#inc')?.textContent === '1', null, { timeout: 5000 }).catch(() => {});
  out.count = await page.textContent('#inc');
  // Hydration kept the runtime components' server markup.
  out.fastKept = (await page.textContent('#fast')) === fast;
  out.slowKept = (await page.textContent('#slow')) === 'slow done';
} finally {
  await browser.close();
}
console.log(JSON.stringify(out));
