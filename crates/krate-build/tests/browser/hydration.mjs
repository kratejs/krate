// Serves a dist directory and checks that hydration keeps the build's
// <picture> and <svg> while the page stays interactive.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { live, patient } from '../../../krate-bundler/scripts/live.mjs';


const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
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
const browser = await playwright[process.env.KRATE_BROWSER || 'chromium'].launch();
const page = patient(await browser.newPage());
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
await page.addInitScript(() => {
  const observe = new MutationObserver(() => {
    window.originalPicture ||= document.querySelector('picture');
    window.originalToken ||= document.querySelector('aside pre code span');
    window.originalIcon ||= document.querySelector('svg.icon');
  });
  observe.observe(document, { childList: true, subtree: true });
});
await page.goto(`http://127.0.0.1:${port}/`);
await page.waitForLoadState('networkidle');
await live(page);
const initial = await page.evaluate(() => [
  !!document.querySelector('svg.live circle'),
  document.querySelector('section img')?.getAttribute('src'),
  document.querySelector('section code')?.textContent,
]);
await page.click('#b');
await page.click('#b');
const out = await page.evaluate(() => ({
  highlight: document.querySelector('aside pre')?.dataset.highlightLines,
  preserved: !!window.originalToken && window.originalToken === document.querySelector('aside pre code span') && window.originalPicture === document.querySelector('picture') && window.originalIcon === document.querySelector('svg.icon'),
  live: [
    !!document.querySelector('svg.live rect'),
    !!document.querySelector('svg.mounted circle'),
    document.querySelector('svg.live')?.getAttribute('width'),
    document.querySelector('section img')?.getAttribute('src'),
    document.querySelector('section code')?.textContent,
    document.querySelector('section code')?.className,
    !!document.querySelector('svg.named ellipse'),
  ],
  button: document.querySelector('#b').textContent,
  picture: !!document.querySelector('picture > img[srcset]'),
  sources: document.querySelectorAll('picture > source').length,
  svg: !!document.querySelector('svg.icon path'),
  img: document.querySelector('picture img')?.currentSrc ?? '',
}));
console.log(JSON.stringify({ ...out, initial, errors }));
await browser.close();
server.close();
