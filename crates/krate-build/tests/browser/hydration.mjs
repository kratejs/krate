// Serves a dist directory and checks that hydration keeps the build's
// <picture> and <svg> while the page stays interactive.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';


const require = createRequire(new URL('../../../../package.json', import.meta.url));
const { chromium } = require('playwright');
const dist = process.argv[2];
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png', '.svg': 'image/svg+xml' };
const server = http.createServer((req, res) => {
  let p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  if (p.endsWith('/')) p += 'index.html';
  const f = path.join(dist, p);
  if (!f.startsWith(dist) || !fs.existsSync(f)) { res.writeHead(404); res.end(); return; }
  res.writeHead(200, { 'content-type': types[path.extname(f)] || 'application/octet-stream' });
  fs.createReadStream(f).pipe(res);
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const port = server.address().port;
const browser = await chromium.launch();
const page = await browser.newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
await page.goto(`http://127.0.0.1:${port}/`);
await page.waitForLoadState('networkidle');
await page.click('#b');
await page.click('#b');
const out = await page.evaluate(() => ({
  button: document.querySelector('#b').textContent,
  picture: !!document.querySelector('picture > img[srcset]'),
  sources: document.querySelectorAll('picture > source').length,
  svg: !!document.querySelector('svg.icon path'),
  img: document.querySelector('picture img')?.currentSrc ?? '',
}));
console.log(JSON.stringify({ ...out, errors }));
await browser.close();
server.close();
