// Drives a streamed <Suspense> page in one browser engine:
//   node streaming.mjs <page URL> <chromium|firefox|webkit>
// and prints what it saw as JSON: when the fallback and the slow content
// showed, whether a fallback came back after hydration, and the live page.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [url, engine] = process.argv.slice(2);

const browser = await playwright[engine].launch();
const out = { engine, errors: [] };
try {
  const page = await browser.newPage();
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') out.errors.push(m.text());
  });
  // Records every fallback that is added after the document finished.
  await page.addInitScript(() => {
    window.__fallbacks = [];
    // What was there first: asked from outside, a busy machine answers late.
    const early = new MutationObserver(() => {
      if (!document.querySelector('#fb-slow')) return;
      window.__early = !document.querySelector('#slow');
      early.disconnect();
    });
    early.observe(document, { childList: true, subtree: true });
    new MutationObserver((ms) => {
      if (document.readyState === 'loading') return;
      for (const m of ms) for (const n of m.addedNodes) {
        if (n.nodeType === 1 && /^fb-/.test(n.id || '')) window.__fallbacks.push(n.id);
      }
    }).observe(document, { childList: true, subtree: true });
  });
  const start = Date.now();
  await page.goto(url, { waitUntil: 'commit' });
  await page.waitForSelector('#slow', { state: 'attached' });
  out.slowAt = Date.now() - start;
  await page.waitForLoadState('load');
  out.fallbackFirst = await page.evaluate(() => window.__early);
  // The client loads its own data again; the server content must stay.
  await page.waitForTimeout(900);
  out.fallbackAfter = await page.evaluate(() => window.__fallbacks.length > 0 || !!document.querySelector('[id^="fb-"]'));
  await page.click('#inc');
  await page.click('#inc');
  await page.waitForFunction(() => document.querySelector('#inc').textContent === '2', null, { timeout: 3000 }).catch(() => {});
  out.count = await page.textContent('#inc');
  out.ext = await page.getAttribute('#inc', 'data-ext');
  out.slowText = await page.textContent('#slow');
  out.order = await page.$$eval('main > *', (els) => els.map((e) => e.id || e.tagName));
} catch (e) {
  out.failure = String((e && e.stack) || e);
} finally {
  await browser.close();
}
process.stdout.write(JSON.stringify(out));
