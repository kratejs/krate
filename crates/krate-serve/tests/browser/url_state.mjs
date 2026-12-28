// A page that keeps state in its URL (router.push and replace, links and
// history steps that change only the query or the hash), in one engine:
//   node url_state.mjs <base URL> <chromium|firefox|webkit>
// Prints what each step left as JSON.
import { createRequire } from 'node:module';
import { patient, routed } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);
const browser = await playwright[engine].launch();
const context = await browser.newContext();

async function tab(path, run) {
  const page = patient(await context.newPage());
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  await page.addInitScript(() => {
    window.__ends = 0;
    addEventListener('krate:navigate-end', () => window.__ends++);
  });
  await page.goto(base + path);
  await routed(page);
  await page.waitForLoadState('networkidle');
  // Typed URLs of this page from here on are the router's requests.
  let requests = 0;
  page.on('request', (r) => { if (new URL(r.url()).pathname === path.split('?')[0]) requests++; });
  // Runs a step and waits for the navigation it makes to end.
  const step = async (fn) => {
    const n = await page.evaluate(() => window.__ends);
    await fn();
    await page.waitForFunction((n) => window.__ends > n, n);
  };
  const state = () => page.evaluate(() => ({
    url: location.search + location.hash,
    seen: document.querySelector('#seen')?.textContent,
    count: document.querySelector('#count')?.textContent,
    server: document.querySelector('#server')?.textContent,
    focused: document.activeElement.id,
    caret: document.activeElement.selectionStart ?? null,
    top: scrollY > 0 ? 'scrolled' : 'top',
  }));
  const out = await run(page, step, state).catch((e) => ({ failed: e.message.split('\n')[0] }));
  await page.close();
  return { ...out, requests, errors };
}

// Types into the search box, whose handler replaces the query.
const search = async (page, step, state) => {
  const out = {};
  await page.click('#count');
  const length = await page.evaluate(() => { window.__input = document.querySelector('#q'); return history.length; });
  await page.click('#q');
  for (const c of 'tea') await step(() => page.keyboard.type(c));
  await step(() => page.keyboard.press('ArrowLeft').then(() => page.keyboard.type('m')));
  out.typed = await state();
  out.kept = await page.evaluate((n) => [document.querySelector('#q') === window.__input, history.length - n], length);
  return out;
};

const [still, live, plain] = await Promise.all([
  tab('/still/', async (page, step, state) => {
    const out = await search(page, step, state);
    await step(() => page.click('#push'));
    out.pushed = await state();
    await step(() => page.click('#link'));
    out.linked = await state();
    await step(() => page.click('#hash'));
    out.hash = await state();
    await step(() => page.goBack());
    await step(() => page.goBack());
    out.back = await state();
    await step(() => page.goBack());
    out.first = await state();
    await step(() => page.goForward());
    out.forward = await state();
    return out;
  }),
  tab('/live/', search),
  // A page without a script, reached by the router: its links ask the server.
  tab('/', async (page, step, state) => {
    await step(() => page.click('#to-list'));
    const first = await state();
    await step(() => page.click('#next'));
    return { first, next: await state() };
  }),
]);
await browser.close();
console.log(JSON.stringify({ still, live, plain }));
