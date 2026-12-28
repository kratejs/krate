// Serves a dist directory and drives a createCSSRange widget with and
// without JavaScript: a label checks its radio, and the live text and the
// fill follow from the stylesheet.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { live, patient } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const dist = process.argv[2];
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css' };
const server = http.createServer((req, res) => {
  let p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  if (p.endsWith('/')) p += 'index.html';
  const f = path.join(dist, p);
  if (!f.startsWith(dist) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) { res.writeHead(404); res.end(); return; }
  res.writeHead(200, { 'content-type': types[path.extname(f)] || 'application/octet-stream' });
  fs.createReadStream(f).pipe(res);
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const browser = await playwright[process.env.KRATE_BROWSER || 'chromium'].launch();
const out = {};
for (const js of [false, true]) {
  const ctx = await browser.newContext({ javaScriptEnabled: js });
  const page = patient(await ctx.newPage());
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.waitForLoadState('networkidle');
  if (js) await live(page);
  const read = () => page.evaluate(() => ({
    live: getComputedStyle(document.querySelector('#step .krc-live'), '::after').content,
    fill: document.querySelector('.krc-fill').getBoundingClientRect().width,
  }));
  const before = await read();
  await page.click('#chips label:nth-of-type(3)');
  const after = await read();
  out[js ? 'js' : 'nojs'] = { before, after, errors };
  await ctx.close();
}
console.log(JSON.stringify(out));
await browser.close();
server.close();
