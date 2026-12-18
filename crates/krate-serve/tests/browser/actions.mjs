// Drives the server action fixture in one browser engine:
//   node actions.mjs <base URL> <chromium|firefox|webkit>
// It runs the steps of Go's two React 19 server-action fixtures
// (action_server_direct, action_server_form), a native form post with
// JavaScript off, and prints what it saw as JSON.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);

const browser = await playwright[engine].launch();
const out = { engine, errors: [] };
const watch = (page) => {
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') out.errors.push(m.text());
  });
};
const hydrated = (page) => page.waitForFunction(() => document.documentElement.hasAttribute('data-krate-hydrated') || (window.__log !== undefined), null, { timeout: 5000 }).catch(() => {});
try {
  const page = await browser.newPage();
  watch(page);

  // action_server_direct: a "use server" function called from a handler.
  await page.goto(`${base}/r19-direct/`);
  await hydrated(page);
  await page.waitForTimeout(200);
  await page.click('#load');
  await page.waitForFunction(() => document.querySelector('#user')?.textContent === 'loading', null, { timeout: 1000 }).catch(() => {});
  out.directPending = await page.textContent('#user');
  await page.waitForFunction(() => document.querySelector('#user')?.textContent === 'grace', null, { timeout: 8000 });
  out.direct = await page.textContent('#user');
  out.directLog = await page.evaluate(() => (window.__log || []).filter((l) => String(l).includes('looked up')));

  // action_server_form: useActionState around a server action.
  await page.goto(`${base}/r19-form/`);
  await hydrated(page);
  await page.waitForTimeout(200);
  await page.click('#sign');
  await page.waitForFunction(() => document.querySelector('#sign')?.textContent === 'signing', null, { timeout: 1000 }).catch(() => {});
  out.formPending = await page.textContent('#sign');
  await page.waitForSelector('#error', { timeout: 8000 });
  out.formError = await page.textContent('#error');
  await page.fill('#name', 'Ada');
  await page.click('#sign');
  await page.waitForSelector('#entries li', { timeout: 8000 });
  out.formEntries = await page.$$eval('#entries li', (els) => els.map((e) => e.textContent));
  out.formErrorAfter = await page.$('#error').then((e) => !!e);
  out.formURL = new URL(page.url()).pathname;
  await page.close();

  // Without JavaScript the form posts natively; the server redirects back
  // and the page shows the action's returned state.
  const ctx = await browser.newContext({ javaScriptEnabled: false });
  const nojs = await ctx.newPage();
  watch(nojs);
  await nojs.goto(`${base}/`);
  await nojs.click('[data-testid="validate"] button');
  await nojs.waitForLoadState('load');
  out.nojsURL = new URL(nojs.url()).pathname;
  out.nojsNotice = await nojs.$eval('.krate-flash', (e) => e.textContent).catch(() => null);
  await ctx.close();
} catch (e) {
  out.failure = String((e && e.stack) || e);
} finally {
  await browser.close();
}
process.stdout.write(JSON.stringify(out));
