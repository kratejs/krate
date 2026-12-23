// steps.mjs <dist> <json> [base]: serves a dist directory (under a base path)
// and runs a script per
// page, `[[path, [step, ...]], ...]`. A step is ["click", selector],
// ["click-force", selector] (a click by script),
// ["fill", selector, text], ["mark", selector] (a property on the element)
// (["hover", selector], ["size", width, height], ["eval", expression], whose
// value is recorded, and ["until", expression], which waits until it is truthy)
// or ["read"], which records the text of every [data-t] element, the value
// of its fields and whether it is marked. Prints what each page read and
// its errors; the first reading is the server's HTML with no JavaScript.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { LIMIT, arrived, live, patient } from '../../../krate-bundler/scripts/live.mjs';

const require = createRequire(new URL('../../../../package.json', import.meta.url));
const playwright = require('playwright');
const dist = process.argv[2];
const pages = JSON.parse(process.argv[3]);
const prefix = process.argv[4] || '';
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css' };
const server = http.createServer((req, res) => {
  let p = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  if (!p.startsWith(prefix + '/')) { res.writeHead(404); res.end(); return; }
  p = p.slice(prefix.length);
  if (p.endsWith('/')) p += 'index.html';
  const f = path.join(dist, p);
  if (!f.startsWith(dist) || !fs.existsSync(f)) { res.writeHead(404); res.end(); return; }
  res.writeHead(200, { 'content-type': types[path.extname(f)] || 'application/octet-stream' });
  fs.createReadStream(f).pipe(res);
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const base = `http://127.0.0.1:${server.address().port}${prefix}`;
const browser = await playwright[process.env.KRATE_BROWSER || 'chromium'].launch();
const read = (page) => page.evaluate(() => Object.fromEntries([...document.querySelectorAll('[data-t]')].map((e) => [
  e.dataset.t,
  (e.localName === 'button' ? e.textContent : e.value ?? e.textContent) + (e.marked ? '*' : ''),
])));
const out = {};
for (const [route, steps] of pages) {
  const plain = await browser.newContext({ javaScriptEnabled: false });
  const still = patient(await plain.newPage());
  await still.goto(base + route);
  const reads = [await read(still)];
  await plain.close();
  const page = patient(await browser.newPage());
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => { if (m.type() === 'error' && !/404/.test(m.text())) errors.push(m.text()); });
  await page.goto(base + route);
  await page.waitForLoadState('networkidle');
  await live(page);
  for (const [step, selector, value] of steps) {
    if (step === 'click') await page.click(selector, { timeout: LIMIT });
    // As a script or an assistive tool does: also what takes no pointer.
    else if (step === 'click-force') await page.evaluate((q) => document.querySelector(q).click(), selector);
    else if (step === 'fill') await page.fill(selector, value, { timeout: LIMIT });
    else if (step === 'hover') await page.hover(selector, { timeout: LIMIT });
    else if (step === 'until') await page.waitForFunction(selector, null, { timeout: LIMIT }).catch(() => errors.push(`never: ${selector}`));
    else if (step === 'size') await page.setViewportSize({ width: selector, height: value });
    else if (step === 'eval') reads.push(await page.evaluate(selector));
    else if (step === 'mark') await page.evaluate((s) => { document.querySelector(s).marked = true; }, selector);
    else { await page.waitForTimeout(50); reads.push(await read(page)); }
    await arrived(page);
  }
  out[route] = { reads, errors };
  await page.close();
}
await browser.close();
server.close();
process.stdout.write(JSON.stringify(out));
