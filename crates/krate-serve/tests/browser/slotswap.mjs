// Kept wrapper islands whose server children change shape across client
// navigations, back and forward, router.refresh() and an action's refresh
// (Go's island_slotswap.mjs):
//   node slotswap.mjs <base URL> <chromium|firefox|webkit>
// prints, after each step, <main>'s text, which tracked islands are
// mounted, the portals, and whether ShellFrame kept its node and state.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);
const browser = await playwright[engine].launch();
const errors = [];
const steps = {};
const order = [];
try {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  await page.addInitScript(() => {
    window.__ends = 0;
    addEventListener('krate:navigate-end', () => window.__ends++);
  });
  const ends = () => page.evaluate(() => window.__ends);
  const settled = async (n) => {
    await page.waitForFunction((n) => window.__ends > n, n, { timeout: 5000 }).catch(() => errors.push('no navigate-end'));
    await page.waitForFunction(() => [...document.querySelectorAll('krate-island')].every((h) => h.__krateHandle), null, { timeout: 5000 }).catch(() => {});
    await page.waitForTimeout(300);
  };
  const look = () =>
    page.evaluate(() => {
      const main = document.getElementById('main');
      const status = {};
      for (const k of ['x', 'y', 'z', 'w', 'v', 'bwp']) if (window['__' + k]) status[k] = window['__' + k];
      return {
        main: main ? main.textContent : '',
        status,
        portals: document.querySelectorAll('#x-portal').length,
        bump: (document.getElementById('bump') || {}).textContent || '',
        sameBump: document.getElementById('bump') === window.__bump,
      };
    });
  const step = async (name, act, wait) => {
    const n = await ends();
    await act();
    await settled(n);
    if (wait) await page.waitForSelector(wait, { timeout: 5000 }).catch(() => errors.push('no ' + wait + ' at ' + name));
    steps[name] = await look();
    order.push(name);
  };
  await page.goto(base + '/ws/bot/a/');
  await page.waitForSelector('#x');
  await page.waitForFunction(() => window.__x === 'mounted', null, { timeout: 15000 });
  await page.mouse.move(5, 5);
  await page.waitForFunction(() => !!globalThis[Symbol.for('krate.router')], null, { timeout: 5000 });
  await page.waitForTimeout(300);
  await page.click('#bump');
  await page.click('#bump');
  await page.evaluate(() => (window.__bump = document.getElementById('bump')));
  steps.a = await look();
  order.push('a');
  await step('b', () => page.click('#to-b'), '#y');
  await step('back', () => page.goBack(), '#x');
  await step('forward', () => page.goForward(), '#y');
  await step('refresh', async () => {
    await context.addCookies([{ name: 'v', value: '1', url: base }]);
    await page.evaluate(() => globalThis[Symbol.for('krate.router')].refresh());
  }, '#z');
  await step('action', async () => {
    await context.addCookies([{ name: 'v', value: '2', url: base }]);
    await page.click('#save');
  }, '#z');
  await step('list', () => page.click('#nav-m'), '#w');
  await step('detail', () => page.click('#to-detail'), '#v');
  await step('list2', () => page.click('#to-list'), '#w');
  await step('detail2', () => page.goBack(), '#v');
  await step('c', () => page.click('#nav-c'), '#c-page');
} catch (e) {
  errors.push('script: ' + e.message);
} finally {
  await browser.close();
}
console.log(JSON.stringify({ steps, order, errors }));
