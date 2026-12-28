// The accessibility tree of pages in Chromium, through the DevTools protocol, in the
// shape the `ax` command of krate-headless writes.
//
//   node chromium.mjs <playwright's index.mjs> <dist> <out dir> <page.html>...
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { tree } from './tree.mjs';

const [playwright, root, out, ...pages] = process.argv.slice(2);
const { chromium } = await import(pathToFileURL(playwright));
const TYPES = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.json': 'application/json', '.svg': 'image/svg+xml' };
const server = createServer((request, response) => {
  let path = decodeURIComponent(new URL(request.url, 'http://x').pathname);
  if (path.endsWith('/')) path += 'index.html';
  try {
    if (path.includes('..')) throw new Error('outside');
    const body = readFileSync(join(root, path));
    response.writeHead(200, { 'content-type': TYPES[extname(path)] ?? 'application/octet-stream' }).end(body);
  } catch {
    response.writeHead(404).end();
  }
});
await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
const { port } = server.address();
const browser = await chromium.launch();
mkdirSync(out, { recursive: true });
for (const path of pages) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  await page.goto(`http://127.0.0.1:${port}/${path.replace(/index\.html$/, '')}`, { waitUntil: 'load' });
  await page.waitForTimeout(700);
  const client = await page.context().newCDPSession(page);
  await client.send('Accessibility.enable');
  const root = await tree(client);
  const text = JSON.stringify(root).replaceAll(`http://127.0.0.1:${port}`, '');
  writeFileSync(`${out}/${path.replaceAll('/', '_')}.json`, text);
  await page.close();
}
await browser.close();
server.close();
