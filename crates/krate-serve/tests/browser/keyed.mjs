// Keyed islands across router.refresh() (Go's island_keyed.mjs):
//   node keyed.mjs <base URL> <chromium|firefox|webkit>
// prints the cards shown and the server's count after each step as JSON.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);
const browser = await playwright[engine].launch();
const errors = [];
const steps = {};
const mounted = (sel) => {
  const el = document.querySelector(sel);
  const host = el && el.closest('krate-island');
  return !!(host && host.__krateHandle);
};
try {
  const page = await browser.newPage();
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  const look = () =>
    page.evaluate(() => ({
      count: document.getElementById('count').textContent,
      shown: [...document.querySelectorAll('#list .card')].map((e) => e.getAttribute('data-id')),
    }));
  const del = async (id, count) => {
    await page.click(`.card[data-id="${id}"] .del`);
    await page
      .waitForFunction((c) => document.getElementById('count').textContent === c, count, { timeout: 10000 })
      .catch(() => errors.push('no refresh after deleting ' + id));
    await page.waitForTimeout(300);
  };
  await page.goto(`${base}/rows/`);
  await page.waitForFunction(mounted, '.card[data-id="c"] .del');
  steps.load = await look();
  await page.click('.card[data-id="c"] .hide');
  await page.waitForTimeout(100);
  steps['hide-c'] = await look();
  await del('a', '2');
  steps['delete-a'] = await look();
  await del('b', '1');
  steps['delete-b'] = await look();
  await page.reload();
  await page.waitForFunction(mounted, '.card[data-id="c"] .del');
  steps.reload = await look();
  await del('c', '0');
  steps['delete-c'] = await look();
} catch (e) {
  errors.push(String(e && e.stack ? e.stack : e));
} finally {
  await browser.close();
}
console.log(JSON.stringify({ steps, errors }));
