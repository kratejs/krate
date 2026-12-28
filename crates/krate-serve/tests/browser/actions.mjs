// Drives the server action fixture in one browser engine:
//   node actions.mjs <base URL> <chromium|firefox|webkit>
// It runs the steps of Go's two React 19 server-action fixtures
// (action_server_direct, action_server_form), a native form post with
// JavaScript off, and prints what it saw as JSON.
import { createRequire } from 'node:module';
import { live, patient, text } from '../../../krate-bundler/scripts/live.mjs';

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
// Keeps every text an element shows: a pending state may be over before a
// script outside the page asks for it.
const noteTexts = (page, selector) => page.evaluate((s) => {
  window.__texts = [];
  const note = () => window.__texts.push(document.querySelector(s)?.textContent);
  new MutationObserver(note).observe(document.body, { childList: true, subtree: true, characterData: true });
}, selector);
const seen = (page, want) => page.evaluate((t) => (window.__texts.includes(t) ? t : window.__texts), want);
try {
  const page = patient(await browser.newPage());
  watch(page);

  // action_server_direct: a "use server" function called from a handler.
  await page.goto(`${base}/r19-direct/`);
  await live(page);
  await noteTexts(page, '#user');
  await page.click('#load');
  out.direct = await text(page, '#user', 'grace');
  out.directPending = await seen(page, 'loading');
  out.directLog = await page.evaluate(() => (window.__log || []).filter((l) => String(l).includes('looked up')));

  // action_server_form: useActionState around a server action.
  await page.goto(`${base}/r19-form/`);
  await live(page);
  await noteTexts(page, '#sign');
  await page.click('#sign');
  await page.waitForSelector('#error');
  out.formPending = await seen(page, 'signing');
  out.formError = await page.textContent('#error');
  await page.fill('#name', 'Ada');
  await page.click('#sign');
  await page.waitForSelector('#entries li');
  out.formEntries = await page.$$eval('#entries li', (els) => els.map((e) => e.textContent));
  out.formErrorAfter = await page.$('#error').then((e) => !!e);
  out.formURL = new URL(page.url()).pathname;
  await page.close();

  // Without JavaScript the form posts natively; the server redirects back
  // and the page shows the action's returned state.
  const ctx = await browser.newContext({ javaScriptEnabled: false });
  const nojs = patient(await ctx.newPage());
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
