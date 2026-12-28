// Drives a streamed <Suspense> page in one browser engine:
//   node streaming.mjs <page URL> <chromium|firefox|webkit> <gate URL>
// and prints what it saw as JSON: whether the fallback showed before
// the slow content, whether a fallback came back after hydration, and the live page.
import { createRequire } from 'node:module';
import { live, patient, text } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [url, engine, gate] = process.argv.slice(2);

const browser = await playwright[engine].launch();
const out = { engine, errors: [] };
try {
  const page = patient(await browser.newPage());
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') out.errors.push(m.text());
  });
  // Records every fallback that is added after the document finished.
  await page.addInitScript(() => {
    window.__fallbacks = [];
    new MutationObserver((ms) => {
      if (document.readyState === 'loading') return;
      for (const m of ms) for (const n of m.addedNodes) {
        if (n.nodeType === 1 && /^fb-/.test(n.id || '')) window.__fallbacks.push(n.id);
      }
    }).observe(document, { childList: true, subtree: true });
  });
  // The slow part is held back until the fallback shows.
  await fetch(`${gate}close/shown-slow`);
  await page.goto(url, { waitUntil: 'commit' });
  await page.waitForSelector('#fb-slow', { state: 'attached' });
  out.fallbackFirst = await page.evaluate(() => !document.querySelector('#slow'));
  await fetch(`${gate}open/shown-slow`);
  await page.waitForSelector('#slow', { state: 'attached' });
  await live(page);
  // The client loads its own data again; the server content must stay.
  await page.waitForTimeout(900);
  out.fallbackAfter = await page.evaluate(() => window.__fallbacks.length > 0 || !!document.querySelector('[id^="fb-"]'));
  await page.click('#inc');
  await page.click('#inc');
  out.count = await text(page, '#inc', '2');
  out.ext = await page.getAttribute('#inc', 'data-ext');
  out.slowText = await page.textContent('#slow');
  out.order = await page.$$eval('main > *', (els) => els.map((e) => e.id || e.tagName));
} catch (e) {
  out.failure = String((e && e.stack) || e);
} finally {
  await browser.close();
}
process.stdout.write(JSON.stringify(out));
