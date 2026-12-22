// error.tsx in the browser, on the site of tests/fixtures/error-boundary:
//   node error_boundary.mjs <origin> <chromium|firefox|webkit> [server|dev]
// With `server` the pages under its async layout are opened too; with `dev`
// also, and the clicks go to the elements under the dev overlay. Prints what
// went wrong, one line each, and exits with 1 then.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [origin, engine, server] = process.argv.slice(2);
const dev = server === 'dev';

const failures = [];
const browser = await playwright[engine].launch();

// The scenarios run side by side, each in a context of its own.
const running = [];
const scenario = (...args) => void running.push(open(...args));

async function open(name, path, run) {
  const context = await browser.newContext({ extraHTTPHeaders: { 'x-user': 'ann' } });
  const page = await context.newPage();
  page.setDefaultTimeout(dev ? 20000 : 8000);
  if (dev) page.click = (selector) => page.dispatchEvent(selector, 'click');
  const uncaught = [];
  const logged = [];
  page.on('pageerror', (e) => uncaught.push(e.message));
  page.on('console', (m) => m.type() === 'error' && logged.push(m.text()));
  const is = (what, got, want) => {
    if (JSON.stringify(got) !== JSON.stringify(want)) failures.push(`${name}: ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
  };
  const text = (selector) => page.textContent(selector);
  const count = (selector) => page.locator(selector).count();
  try {
    await page.goto(origin + path, { waitUntil: dev ? 'load' : 'networkidle' });
    // A dev page keeps a connection open, so it is never idle.
    if (dev) await page.waitForTimeout(3000);
    await run({ page, is, text, count, uncaught, logged });
  } catch (e) {
    failures.push(`${name}: ${e.message.split('\n').slice(0, 3).join(' ')} | ${uncaught.join(' | ')} | ${(await page.innerHTML('#root').catch(() => '')).slice(0, 600)}`);
  }
  await context.close();
}

/** The error page is there, in the layouts, and nothing went uncaught. */
async function shown({ page, is, text, count, uncaught, logged }, message) {
  await page.waitForSelector('#error');
  is('message', await text('#message'), message);
  is('digest', await text('#digest'), '""');
  is('content left', await count('#content'), 0);
  is('error pages', await count('#error'), 1);
  is('order', await page.evaluate(() => [...document.querySelectorAll('h1, #error, #after, #footer')].map((e) => e.id || e.localName)), ['h1', 'error', 'after', 'footer']);
  is('uncaught', uncaught, []);
  // Firefox gives no message of a logged error.
  is('logged', logged.some((l) => engine === 'firefox' || l.includes(message)), true);
}

const layoutKept = async ({ page, is, text }, n) => {
  await page.click('#layout');
  is('layout state', await text('#layout'), String(n));
};

for (const [how, message] of [['update', 'update failed'], ['effect', 'effect failed'], ['mount', 'mount failed'], ['rows', 'row failed']]) {
  scenario(how, '/shop/', async (t) => {
    const { page, is, text, count } = t;
    await layoutKept(t, 1);
    await page.evaluate(() => { window.footer = document.getElementById('footer'); });
    if (how === 'update') await page.click('#update');
    await page.click('#' + how);
    await shown(t, message);
    is('footer kept', await page.evaluate(() => window.footer === document.getElementById('footer')), true);
    is('its styles', await page.evaluate(() => getComputedStyle(document.getElementById('error')).borderTopColor), 'rgb(200, 0, 0)');
    await layoutKept(t, 2);
    // The error page is a live component.
    await page.click('#count');
    is('error page state', await text('#count'), '1');
    // Its content comes back as new, and can fail again.
    await page.click(how === 'effect' ? '#retry' : '#reset');
    await page.waitForSelector('#content');
    is('error page gone', await count('#error'), 0);
    is('fresh state', await text('#update'), '0');
    is('context of the layout', await page.getAttribute('#handler', 'title'), 'in the shop');
    await page.click('#update');
    is('content works', await text('#update'), '1');
    await page.click('#update');
    await shown(t, 'update failed');
    await layoutKept(t, 3);
  });
}

scenario('event handler', '/shop/', async ({ page, is, count, uncaught }) => {
  await page.click('#handler');
  is('uncaught', uncaught.map((e) => e.replace(/^Error: /, '')), ['handler failed']);
  is('error pages', await count('#error'), 0);
  await page.click('#update');
  is('page works', await page.textContent('#update'), '1');
});

scenario('render', '/shop/render/', async (t) => {
  await shown(t, 'render failed');
  await layoutKept(t, 1);
  await t.page.click('#reset');
  await shown(t, 'render failed');
  await t.page.evaluate(() => { window.renderWorks = true; });
  await t.page.click('#reset');
  await t.page.waitForSelector('#fixed');
  t.is('content', await t.text('#content'), 'beforerenderedbehind');
  t.is('error pages', await t.count('#error'), 0);
});

scenario('inside out', '/shop/inner/', async (t) => {
  await t.page.click('#effect');
  await t.page.waitForSelector('#inner-error');
  t.is('inner message', await t.text('#inner-error'), 'effect failed');
  t.is('outer page', await t.count('#error'), 0);
  t.is('uncaught', t.uncaught, []);
});

scenario('an error page that fails', '/shop/inner/', async (t) => {
  await t.page.click('#update');
  await t.page.click('#update');
  await shown(t, 'the inner page failed too');
  t.is('inner page', await t.count('#inner-error'), 0);
  await t.page.click('#reset');
  await t.page.waitForSelector('#content');
  t.is('content back', await t.text('#update'), '0');
});

scenario('client navigation', '/', async (t) => {
  const { page, is, count } = t;
  await page.evaluate(() => { window.same = true; });
  await page.click('#to-shop');
  await page.waitForSelector('#effect');
  await page.click('#effect');
  await shown(t, 'effect failed');
  await page.click('#to-home');
  await page.waitForSelector('#home');
  is('error page gone', await count('#error'), 0);
  await page.click('#to-render');
  await shown(t, 'render failed');
  await page.click('#to-shop');
  await page.waitForSelector('#content');
  is('content', await page.textContent('#update'), '0');
  is('one document', await page.evaluate(() => window.same), true);
});

if (server) {
  scenario('client page, async layout', '/app/client/', async (t) => {
    await t.page.click('#effect');
    await shown(t, 'effect failed');
    t.is('server layout', await t.text('h1'), 'Hello ann');
    await Promise.all([t.page.waitForNavigation(), t.page.click('#reset')]);
    await t.page.waitForSelector('#content');
    await t.page.click('#update');
    t.is('content works', await t.text('#update'), '1');
  });
  scenario('render, async layout', '/app/render/', (t) => shown(t, 'render failed'));
  scenario('island of a server page', '/app/server/', async (t) => {
    await t.page.click('#widget');
    await shown(t, 'widget failed');
  });
}

await Promise.all(running);
await browser.close();
if (failures.length) {
  console.error(failures.join('\n'));
  process.exit(1);
}
