// Keyed islands across router.refresh() (Go's island_keyed.mjs):
//   node keyed.mjs <base URL> <chromium|firefox|webkit>
// prints the cards shown and the server's count after each step as JSON.
import { createRequire } from 'node:module';
import { LIMIT, mounted, patient } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);
const browser = await playwright[engine].launch();
const errors = [];
const steps = {};
try {
  const page = patient(await browser.newPage());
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
    // The count and the list come with the same refresh.
    await page
      .waitForFunction(([c, gone]) => document.getElementById('count').textContent === c && !document.querySelector(`#list .card[data-id="${gone}"]`), [count, id], { timeout: LIMIT })
      .catch(() => errors.push('no refresh after deleting ' + id));
  };
  await page.goto(`${base}/rows/`);
  for (const id of 'abc') await mounted(page, `.card[data-id="${id}"] .del`);
  steps.load = await look();
  await page.click('.card[data-id="c"] .hide');
  await page.waitForSelector('.card[data-id="c"]', { state: 'detached' });
  steps['hide-c'] = await look();
  await del('a', '2');
  steps['delete-a'] = await look();
  await del('b', '1');
  steps['delete-b'] = await look();
  await page.reload();
  await mounted(page, '.card[data-id="c"] .del');
  steps.reload = await look();
  await del('c', '0');
  steps['delete-c'] = await look();
} catch (e) {
  errors.push(String(e && e.stack ? e.stack : e));
} finally {
  await browser.close();
}
console.log(JSON.stringify({ steps, errors }));
