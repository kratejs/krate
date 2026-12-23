// The accessibility tree of pages in Chromium, through the DevTools protocol, in the
// shape the `ax` command of krate-headless writes.
//
//   node chromium.mjs <playwright's index.mjs> <dist> <out dir> <page.html>...
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join } from 'node:path';
import { pathToFileURL } from 'node:url';

const [playwright, root, out, ...pages] = process.argv.slice(2);
const { chromium } = await import(pathToFileURL(playwright));
const SKIP = new Set(['none', 'generic', 'InlineTextBox', 'LineBreak']);
const KEEP = ['focusable', 'focused', 'disabled', 'readonly', 'required', 'multiselectable', 'multiline', 'modal', 'busy', 'atomic', 'checked', 'pressed', 'expanded', 'selected', 'level', 'valuemin', 'valuemax', 'url', 'live', 'invalid', 'roledescription'];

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
  const { nodes } = await client.send('Accessibility.getFullAXTree');
  const byId = new Map(nodes.map((n) => [n.nodeId, n]));
  // A page that is only there to hold something has its content in its place.
  const told = (n) => {
    const children = (n.childIds ?? []).flatMap((id) => (byId.has(id) ? told(byId.get(id)) : []));
    const role = n.role?.value ?? '';
    const name = n.name?.value ?? '';
    const props = Object.fromEntries((n.properties ?? []).map((p) => [p.name, p.value.value]));
    const bare = SKIP.has(role) && !(role === 'generic' && (name || props.focusable));
    if (n.ignored || bare || role === '') return children;
    const node = { role, name };
    if (n.description?.value) node.description = n.description.value;
    if (n.value?.value !== undefined && n.value.value !== '') node.value = String(n.value.value);
    for (const key of KEEP) {
      const value = props[key];
      if (value === undefined || value === false || value === '') {
        if (!['checked', 'pressed', 'expanded', 'selected'].includes(key) || value === undefined) continue;
      }
      node[key] = String(value);
    }
    if (children.length) node.children = children;
    return [node];
  };
  const root = told(nodes.find((n) => !n.parentId));
  const text = JSON.stringify(root[0]).replaceAll(`http://127.0.0.1:${port}`, '');
  writeFileSync(`${out}/${path.replaceAll('/', '_')}.json`, text);
  await page.close();
}
await browser.close();
server.close();
