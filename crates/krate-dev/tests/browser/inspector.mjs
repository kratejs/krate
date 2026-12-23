// The dev overlay's component inspector on a page the krate-rs dev server
// built: node inspector.mjs <base URL> <engine>. Prints what it saw as JSON.
//
// The page must carry the component table and data-kd markers, hydrate
// with them in place, and Alt+I must draw an outline for the instances.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);
const browser = await playwright[engine].launch();
const out = { errors: [] };
try {
  const page = await browser.newPage();
  // Resources outside the dev server (none of the inspector's) are left
  // out: the test may run without a network.
  out.external = [];
  page.on('requestfailed', (r) => {
    if (!r.url().startsWith(base)) out.external.push(r.url());
  });
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error' && !/ERR_NAME_NOT_RESOLVED|ERR_INTERNET_DISCONNECTED/.test(m.text())) out.errors.push(m.text());
  });
  await page.goto(base + '/');
  await page.waitForFunction(() => document.querySelector('krate-dev') && document.querySelector('#n'));
  // A click before the page hydrates does nothing: it clicks until one counts.
  const counted = () => page.waitForFunction(() => document.querySelector('#n').textContent !== '0', null, { timeout: 1000 });
  for (let tries = 1; ; tries++) {
    await page.click('#inc');
    if (await counted().then(() => true, () => false)) break;
    if (tries === 30) throw new Error('no click counts: the page did not hydrate');
  }
  Object.assign(
    out,
    await page.evaluate(() => {
      const table = JSON.parse(document.getElementById('__krate_dev_components')?.textContent || 'null');
      const marked = [...document.querySelectorAll('[data-kd]')].map((el) => [el.localName, el.getAttribute('data-kd')]);
      return { table, marked, count: document.querySelector('#n').textContent };
    }),
  );
  await page.keyboard.press('Alt+KeyI');
  await page.waitForFunction(() => document.querySelector('krate-dev')?.shadowRoot?.querySelectorAll('.ins .ob').length > 0, null, { timeout: 5000 });
  out.outlines = await page.evaluate(() =>
    [...document.querySelector('krate-dev').shadowRoot.querySelectorAll('.ins .ob')].map((o) => o.textContent.trim()),
  );
} catch (e) {
  out.failure = String(e);
} finally {
  await browser.close();
}
console.log(JSON.stringify(out));
