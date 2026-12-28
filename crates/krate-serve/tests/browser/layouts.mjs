// Navigation between the layouts of route groups, below a client provider and
// a root error.tsx (see layouts_of_route_groups_navigate in it/islands.rs):
//   node layouts.mjs <chromium|firefox|webkit> <base URL>
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { LIMIT, patient, routed } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const [engine, base] = process.argv.slice(2);
const browser = await require('playwright')[engine].launch();
const errors = [];
try {
  const page = patient(await browser.newPage());
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  const open = async (path) => {
    await page.goto(base + path);
    await routed(page);
    await mounted();
    await page.evaluate(() => {
      window.__ends = 0;
      addEventListener('krate:navigate-end', () => window.__ends++);
    });
  };
  const mounted = () => page.waitForFunction(() => [...document.querySelectorAll('krate-island')].every((h) => h.__krateHandle), null, { timeout: LIMIT });
  // A full load would lose window.__ends.
  const go = async (act) => {
    const n = await page.evaluate(() => window.__ends);
    await act();
    await page.waitForFunction((n) => window.__ends > n, n, { timeout: LIMIT });
    await mounted();
  };
  const text = (sel) => page.locator(sel).allTextContents();
  const shows = (sel, want) => page.waitForFunction(([sel, want]) => [...document.querySelectorAll(sel)].map((e) => e.textContent).join(',') === want, [sel, want], { timeout: LIMIT });
  const announced = () => page.evaluate(() => {
    const at = document.getElementById('__krate-route-announcer');
    return [at?.getAttribute('aria-live'), at?.textContent];
  });

  // The server snapshot hydrates, then the browser's shows, in place.
  await open('/');
  await shows('#support', 'browser 0');
  await page.click('#support');
  await shows('#support', 'browser 1');
  assert.deepEqual(await announced(), ['assertive', '']);

  // Between the groups, and back: the provider and the page are there.
  await go(() => page.click('#to-rows'));
  assert.deepEqual([await text('h1'), await text('#site')], [['Rows'], []]);
  assert.deepEqual(await announced(), ['assertive', 'Rows']);
  await go(() => page.goBack());
  assert.deepEqual([await text('h1'), await text('#app')], [['Home'], []]);
  await page.click('#bump');
  await shows('#bump', '1');
  await go(() => page.goForward());

  // Rows that are islands are in the table, once, and work: after a
  // navigation and in a document.
  const rows = async () => {
    assert.equal(await page.locator('tr').count(), 2);
    for (const id of ['#count', '#radix']) await page.click('#rows ' + id + ' td');
    await shows('#rows tr', '1x,1');
  };
  await rows();
  await open('/rows');
  await rows();

  // Another query: the rows of the server follow it, none and all of them.
  await open('/users');
  for (const [link, want] of [['#find-b', 'bo,brit'], ['#find-z', ''], ['#find-all', 'ada,bo,brit,cy']]) {
    await go(() => page.click(link));
    await shows('#plain tr', want);
    await shows('#live tr', want);
  }
  await page.click('#live td');
  await shows('#live tr', '');

  // A link in a Radix menu closes it.
  await page.click('#menu');
  await go(() => page.click('#menu-rows'));
  await page.waitForFunction(() => !document.getElementById('content') && document.body.style.pointerEvents !== 'none', null, { timeout: LIMIT });
  assert.deepEqual(await text('h1'), ['Rows']);
} catch (e) {
  errors.push(e.stack);
} finally {
  await browser.close();
}
if (errors.length) {
  console.error(errors.join('\n'));
  process.exit(1);
}
