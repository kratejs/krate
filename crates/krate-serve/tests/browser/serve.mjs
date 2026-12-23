// Drives a running Krate server in one browser engine:
//   node serve.mjs <base URL> <chromium|firefox|webkit>
// and prints what it saw as JSON.
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const [base, engine] = process.argv.slice(2);

const browser = await playwright[engine].launch();
const out = { engine, errors: [] };
try {
  const page = await browser.newPage();
  page.on('pageerror', (e) => out.errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') out.errors.push(m.text());
  });

  // Streaming: the shell, the fast hole and the fallback show before the
  // slow hole has rendered; the slow hole then replaces the fallback. The
  // page itself notes what is there when the fallback appears: asked from
  // here, a busy machine answers after the slow hole came.
  await page.addInitScript(() => {
    const seen = new MutationObserver(() => {
      if (!document.querySelector('#fallback')) return;
      const has = (id) => !!document.querySelector(id);
      window.__early = { fast: has('#fast'), slow: has('#slow') };
      seen.disconnect();
    });
    seen.observe(document, { childList: true, subtree: true });
  });
  const start = Date.now();
  await page.goto(`${base}/stream/`, { waitUntil: 'commit' });
  await page.waitForSelector('#slow', { state: 'attached' });
  out.slowAt = Date.now() - start;
  await page.waitForLoadState('load');
  const early = await page.evaluate(() => window.__early);
  out.fastEarly = early?.fast;
  out.slowEarly = early?.slow;
  out.fallbackGone = await page.evaluate(() => !document.querySelector('#fallback'));
  out.fastText = await page.textContent('#fast');
  // Hydration keeps the runtime components' markup and makes the page live.
  await page.waitForFunction(() => document.querySelector('#inc'));
  for (let i = 0; i < 20; i++) {
    await page.click('#inc');
    if ((await page.textContent('#inc')) !== '0') break;
    await page.waitForTimeout(100);
  }
  await page.click('#inc');
  out.count = await page.textContent('#inc');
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
