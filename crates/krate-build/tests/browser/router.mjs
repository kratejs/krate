// Serves a dist directory and checks the client router, which the boot
// module loads after the page: when it is requested, client navigation,
// prefetch on hover, head sync and scroll restoration on history traversal.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const dist = process.argv[2];
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css' };
const prefetches = [];
const server = http.createServer((req, res) => {
  let p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  if (req.headers['x-krate-prefetch']) prefetches.push(p);
  if (p.endsWith('/')) p += 'index.html';
  const f = path.join(dist, p);
  if (!f.startsWith(dist) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) { res.writeHead(404); res.end(); return; }
  res.writeHead(200, { 'content-type': types[path.extname(f)] || 'application/octet-stream' });
  fs.createReadStream(f).pipe(res);
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const origin = `http://127.0.0.1:${server.address().port}`;
const browser = await playwright[process.env.KRATE_BROWSER || 'chromium'].launch();
const page = await browser.newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
page.on('response', (r) => { if (r.status() >= 400) errors.push(`${r.status()} ${r.url()}`); });
// When the router module is requested, relative to the load event.
await page.addInitScript(() => {
  window.__loaded = false;
  addEventListener('load', () => { window.__loaded = true; });
});
let routerAfterLoad = null;
page.on('request', async (r) => {
  if (/router/.test(r.url()) && routerAfterLoad === null) {
    routerAfterLoad = await page.evaluate(() => window.__loaded).catch(() => null);
  }
});
const routerLoaded = page.waitForResponse((r) => /router/.test(r.url()));
await page.goto(`${origin}/`);
const hydrated = await page.evaluate(async () => {
  for (let i = 0; i < 100 && !document.querySelector('#b'); i++) await new Promise((r) => setTimeout(r, 20));
  return true;
});
await page.click('#b');
const home = await page.textContent('#b');
await page.waitForLoadState('networkidle');
await page.evaluate(() => { window.__kept = true; });
// The router listens for hovers once it has started.
await routerLoaded;
await page.waitForTimeout(100);
const prefetched = page.waitForRequest((r) => !!r.headers()['x-krate-prefetch'], { timeout: 5000 }).catch(() => null);
await page.hover('#about');
await prefetched;
await page.waitForLoadState('networkidle');
await page.evaluate(() => scrollTo(0, 1500));
const scrolled = await page.evaluate(() => scrollY);
// A scripted click: Playwright's would scroll the link into view first.
await page.evaluate(() => document.querySelector('#about').click());
await page.waitForSelector('#c');
await page.click('#c');
const about = await page.evaluate(() => ({
  count: document.querySelector('#c').textContent,
  path: location.pathname,
  client: window.__kept === true,
  title: document.title,
  description: document.querySelector('meta[name=description]')?.content,
  top: scrollY,
}));
await page.goBack();
await page.waitForSelector('#b');
await page.waitForFunction(() => scrollY > 0, null, { timeout: 2000 }).catch(() => {});
// Late styles would shift the page under the restored position.
await page.waitForTimeout(400);
const back = await page.evaluate(() => ({
  path: location.pathname,
  client: window.__kept === true,
  title: document.title,
  description: document.querySelector('meta[name=description]')?.content,
  scroll: scrollY,
}));
await page.click('#b');
const again = await page.textContent('#b');
console.log(JSON.stringify({ hydrated, home, routerAfterLoad, prefetches, scrolled, about, back, again, errors }));
await browser.close();
server.close();
