// Serves a dist directory under a base path (and nothing outside it), then
// checks that the page hydrates, that a link navigates on the client, and
// that every request resolved.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { arrived, live, patient, routed } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const dist = process.argv[2];
const base = process.argv[3];
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png', '.svg': 'image/svg+xml', '.webp': 'image/webp', '.jpg': 'image/jpeg' };
const server = http.createServer((req, res) => {
  const url = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  if (!url.startsWith(base + '/')) { res.writeHead(404); res.end(); return; }
  let p = url.slice(base.length);
  if (p.endsWith('/')) p += 'index.html';
  const f = path.join(dist, p);
  if (!f.startsWith(dist) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) { res.writeHead(404); res.end(); return; }
  res.writeHead(200, { 'content-type': types[path.extname(f)] || 'application/octet-stream' });
  fs.createReadStream(f).pipe(res);
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const origin = `http://127.0.0.1:${server.address().port}`;
const browser = await playwright[process.env.KRATE_BROWSER || 'chromium'].launch();
const page = patient(await browser.newPage());
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
page.on('response', (r) => { if (r.status() >= 400) errors.push(`${r.status()} ${r.url()}`); });
page.on('requestfailed', (r) => errors.push(`failed ${r.url()}`));
await page.goto(`${origin}${base}/`);
await routed(page);
await page.click('#b');
await page.click('#b');
const home = await page.textContent('#b');
await page.evaluate(() => { window.__kept = true; });
await page.click('#go');
await page.waitForSelector('#c');
await arrived(page);
await page.click('#c');
await page.waitForLoadState('networkidle');
const out = await page.evaluate(() => ({
  about: document.querySelector('#c').textContent,
  path: location.pathname,
  client: window.__kept === true,
  title: document.title,
}));
// A dynamic route's page, loaded directly: its params come from the URL
// below the base path.
await page.goto(`${origin}${base}/items/b/`);
await live(page);
await page.click('#d');
const item = await page.textContent('#d');
console.log(JSON.stringify({ home, ...out, item, errors }));
await browser.close();
server.close();
