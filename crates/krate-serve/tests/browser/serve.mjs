// Drives a running Krate server in one browser engine:
//   node serve.mjs <base URL> <chromium|firefox|webkit> <gate URL>
// (the gate holds the slow part of the page back, see common/mod.rs)
// and prints what it saw as JSON.
import { createRequire } from 'node:module';
import { comes, live, patient, text } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine, gate] = process.argv.slice(2);

const browser = await playwright[engine].launch();
const out = { engine, errors: [] };
try {
  const page = patient(await browser.newPage());
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') out.errors.push(m.text());
  });

  // Streaming: the shell, the fast hole and the fallback show while the slow
  // hole has not rendered; it then replaces the fallback.
  await fetch(`${gate}close/Shown`);
  await page.goto(`${base}/shown/`, { waitUntil: 'commit' });
  await page.waitForSelector('#fallback', { state: 'attached' });
  // The parser may be at any element after it.
  await page.waitForSelector('footer', { state: 'attached' });
  const early = await page.evaluate(() => ['#fast', '#slow'].map((id) => !!document.querySelector(id)));
  [out.fastEarly, out.slowEarly] = early;
  await fetch(`${gate}open/Shown`);
  await page.waitForSelector('#slow', { state: 'attached' });
  await page.waitForLoadState('load');
  out.fallbackGone = await page.evaluate(() => !document.querySelector('#fallback'));
  out.fastText = await page.textContent('#fast');
  // Hydration keeps the runtime components' markup and makes the page live.
  await live(page);
  await comes(page, () => {
    if (document.querySelector('#inc').textContent === '0') document.querySelector('#inc').click();
    return document.querySelector('#inc').textContent !== '0';
  });
  await page.click('#inc');
  out.count = await text(page, '#inc', '2');
  out.fastAfter = await page.textContent('#fast');
  out.slowAfter = await page.textContent('#slow');
  out.order = await page.evaluate(() =>
    [...document.querySelectorAll('main > *')].map((e) =>
      e.matches('krate-island[data-krate-cap]') ? e.querySelector(':scope > :only-child')?.id : e.id || e.localName,
    ),
  );

  // Request-time head of an async page.
  await page.goto(`${base}/posts/42/`);
  out.title = await page.title();
  out.description = await page.getAttribute('meta[name="description"]', 'content');
  out.heading = await page.textContent('h1');

  // SSR reads the request; ISR serves its cached page.
  await page.setExtraHTTPHeaders({ 'x-test': engine });
  await page.goto(`${base}/ssr/`);
  out.ssrHeader = await page.textContent('#hdr');
  const isr = await page.goto(`${base}/isr/`);
  out.isrCache = isr.headers()['x-krate-cache'];

  // The 404 page (the browser logs its status as an error).
  out.errors = [...out.errors];
  page.removeAllListeners('console');
  const missing = await page.goto(`${base}/missing-page/`);
  out.missingStatus = missing.status();
  out.missingText = await page.textContent('h1');
} finally {
  await browser.close();
}
console.log(JSON.stringify(out));
