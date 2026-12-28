// Kept wrapper islands whose server children change shape across client
// navigations, back and forward, router.refresh() and an action's refresh
// (Go's island_slotswap.mjs):
//   node slotswap.mjs <base URL> <chromium|firefox|webkit> <expected JSON>
// (the texts, islands and portals each step ends with, which it waits for)
// prints, after each step, <main>'s text, which tracked islands are
// mounted, the portals, and whether ShellFrame kept its node and state.
import { createRequire } from 'node:module';
import { LIMIT, comes, patient, routed } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine, expected] = process.argv.slice(2);
const wants = JSON.parse(expected);
const browser = await playwright[engine].launch();
const errors = [];
const steps = {};
const order = [];
try {
  const context = await browser.newContext();
  const page = patient(await context.newPage());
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
    await page.waitForFunction((n) => window.__ends > n, n, { timeout: LIMIT }).catch(() => errors.push('no navigate-end'));
    await page.waitForFunction(() => [...document.querySelectorAll('krate-island')].every((h) => h.__krateHandle), null, { timeout: LIMIT }).catch(() => {});
  };
  // Effects of islands that go may run a moment after the swap.
  const ended = (name) => comes(page, ({ has, not, mounted, unmounted, portals }) => {
    const main = document.getElementById('main')?.textContent ?? '';
    return has.every((t) => main.includes(t)) && !not.some((t) => main.includes(t))
      && mounted.every((k) => window['__' + k] === 'mounted') && !unmounted.some((k) => window['__' + k] === 'mounted')
      && document.querySelectorAll('#x-portal').length === portals;
  }, wants[name]);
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
    if (wait) await page.waitForSelector(wait, { timeout: LIMIT }).catch(() => errors.push('no ' + wait + ' at ' + name));
    await ended(name);
    steps[name] = await look();
    order.push(name);
  };
  await page.goto(base + '/ws/bot/a/');
  await page.waitForSelector('#x');
  await page.waitForFunction(() => window.__x === 'mounted', null, { timeout: LIMIT });
  await page.mouse.move(5, 5);
  await routed(page);
  await page.waitForFunction(() => [...document.querySelectorAll('krate-island')].every((h) => h.__krateHandle));
  await page.click('#bump');
  await page.click('#bump');
  await page.evaluate(() => (window.__bump = document.getElementById('bump')));
  await ended('a');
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
