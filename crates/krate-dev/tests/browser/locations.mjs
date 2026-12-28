// Dev source locations on elements the runtime creates in the browser:
// node locations.mjs <base URL> <engine>. Prints what it saw as JSON.
import { createRequire } from 'node:module';
import { live, patient } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);
const browser = await playwright[engine].launch();
const out = { errors: [] };
try {
  const page = patient(await browser.newPage());
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error' && !/ERR_NAME_NOT_RESOLVED|ERR_INTERNET_DISCONNECTED/.test(m.text())) out.errors.push(m.text());
  });
  await page.goto(base + '/');
  await live(page);
  const read = (selector) =>
    page.$$eval(selector, (els) =>
      els.map((el) => ['src', 'comp', 'dyn'].map((n) => el.getAttribute(`data-krate-${n}`) ?? '')),
    );
  out.counter = await read('.counter');
  await page.click('#toggle');
  await page.waitForFunction(() => document.querySelector('em.open') && document.querySelectorAll('span.row').length === 2);
  out.open = await read('em.open');
  out.items = await read('li.item');
  out.rows = await read('span.row');
} catch (e) {
  out.failure = String(e);
} finally {
  await browser.close();
}
console.log(JSON.stringify(out));
