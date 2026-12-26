// node crates/krate-doc/tools/axdiff/check.mjs <fresh output directory>
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { release } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { chromium } from 'playwright';
import { tree } from './tree.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const read = (file) => JSON.parse(readFileSync(file, 'utf8'));
const save = (file, data) => writeFileSync(file, JSON.stringify(data, null, 2) + '\n');

const platforms = {
  darwin: { AXButton: 'button', AXTextField: 'textbox' },
  linux: { Button: 'button', Entry: 'textbox' },
  win32: { 50000: 'button', 50004: 'textbox' },
};
const controls = new Set(['textbox', 'button']);
const roles = { TextInput: 'textbox', Label: 'statictext' };
const properties = ['focusable', 'focused', 'disabled', 'invalid', 'readonly', 'required',
  'modal', 'live', 'atomic', 'value', 'description'];

// Retain the parent relationship, order and text. The two engines use
// different wrappers for label text, row groups and the outer window.
function normalize(node) {
  const role = roles[node.role] ?? node.role.toLowerCase();
  const children = (node.children ?? []).flatMap(normalize);
  if (['window', 'labeltext', 'rowgroup'].includes(role)) return children;
  const item = { role, name: node.role === 'Label' ? node.value : node.name };
  for (const key of properties) {
    if (key === 'value' && role === 'statictext') continue;
    if ((key === 'focused' || key === 'focusable') && !controls.has(role)) continue;
    const v = node[key];
    if (v && !(key === 'invalid' && v === 'false')) item[key] = String(v);
  }
  // The field value is also a text child in Chromium.
  if (children.length && role !== 'textbox') item.children = children;
  return [item];
}

function flat(nodes) {
  return nodes.flatMap((node) => [node, ...flat(node.children ?? [])]);
}

function fields(node, role) {
  return { role, name: node.name, value: node.value ?? '', description: node.description ?? '',
    focused: String(node.focused) === 'true', disabled: String(node.disabled) === 'true' };
}

// Require the distinctive outline color on each side of the focused
// rectangle. Use the same decoder for the two PNGs.
async function outline(page, png, rect) {
  return page.evaluate(async ({ data, rect }) => {
    const img = new Image();
    img.src = 'data:image/png;base64,' + data;
    await img.decode();
    const canvas = new OffscreenCanvas(img.width, img.height);
    const ctx = canvas.getContext('2d');
    ctx.drawImage(img, 0, 0);
    const px = ctx.getImageData(0, 0, img.width, img.height).data;
    const [l, t, r, b] = rect.map(Math.round);
    function count(x0, y0, x1, y1) {
      let n = 0;
      for (let y = Math.max(0, y0); y < Math.min(y1, img.height); y++) {
        for (let x = Math.max(0, x0); x < Math.min(x1, img.width); x++) {
          const i = (y * img.width + x) * 4;
          if (px[i] === 21 && px[i + 1] === 76 && px[i + 2] === 219 && px[i + 3] === 255) n++;
        }
      }
      return n;
    }
    const sides = [count(l - 6, t, l, b), count(l, t - 6, r, t),
      count(r, t, r + 6, b), count(l, b, r, b + 6)];
    const visible = r > l && b > t && sides.every((n, i) => n >= (i % 2 ? r - l : b - t));
    return { sides, visible };
  }, { data: png.toString('base64'), rect });
}

async function check(browser, out, name, steps) {
  const dir = join(out, name);
  const native = read(join(dir, 'native.json'));
  const page = await browser.newPage({ viewport: { width: 400, height: 300 } });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(pathToFileURL(join(here, 'pages', name + '.html')).href);
  const client = await page.context().newCDPSession(page);
  await client.send('Accessibility.enable');
  const reference = [];
  const result = [];
  if (native.length !== steps.length) throw new Error(name + ' step count');
  for (const [i, [key, target]] of steps.entries()) {
    await page.keyboard.press(key);
    const active = await page.evaluate(() => {
      const el = document.activeElement;
      const r = el.getBoundingClientRect();
      return { id: el.id, visible: el.matches(':focus-visible'), rect: [r.left, r.top, r.right, r.bottom] };
    });
    const ax = await tree(client);
    delete ax.url;
    const shot = await page.screenshot({ path: join(dir, 'chromium-' + i + '.png') });
    reference.push({ key, active, tree: ax });
    const row = native[i];
    const rings = {
      chromium: await outline(page, shot, active.rect),
      native: await outline(page, readFileSync(join(dir, 'native-' + i + '.png')), row.active.rect),
    };
    const diff = {};
    const compare = (kind, actual, expected) => {
      if (!isDeepStrictEqual(actual, expected)) diff[kind] = { actual, expected };
    };
    compare('key', row.key, key);
    compare('chromiumFocus', active.id, target);
    compare('domFocus', row.active.id, target);
    compare('treeFocus', flat([row.tree]).filter((n) => n.focused).map((n) => n.id), [target]);
    compare('focusVisible', [active.visible, row.active.visible, rings.chromium.visible, rings.native.visible],
      [true, true, true, true]);
    const expected = normalize(ax);
    compare('accesskit', normalize(row.tree), expected);
    const items = flat(expected);
    const interactive = items.filter((n) => controls.has(n.role)).map((n) => fields(n, n.role));
    compare('named', interactive.every((item) => !!item.name), true);
    compare('focusedControls', interactive.filter((item) => item.focused).length, 1);
    const mapped = flat(row.platform).filter((n) => platforms[process.platform][n.role]);
    compare('adapter', mapped.map((n) => fields(n, platforms[process.platform][n.role])), interactive);
    if (name === 'error') {
      const field = mapped.find((n) => platforms[process.platform][n.role] === 'textbox');
      if (process.platform !== 'darwin') compare('required', field?.required, true);
      if (process.platform === 'linux') compare('invalidEntry', field?.invalid, key === 'Enter');
    }
    if (name === 'modal' && process.platform !== 'win32') {
      compare('adapterModal', flat(row.platform).some((n) => n.modal), target !== 'open');
    }
    if (name === 'error' && key === 'Enter') {
      compare('invalid', items.some((n) => n.invalid === 'true' && n.description === 'Enter a title'), true);
      compare('announcement', items.some((n) => n.role === 'alert' && n.live === 'assertive'), true);
    }
    if (name === 'note' && key === 'Enter') {
      compare('save', items.some((n) => n.role === 'status' && n.live === 'polite'
        && n.children?.[0]?.name === 'Saved Café 🦀x'), true);
    }
    if (name === 'modal') compare('modal', items.some((n) => n.modal === 'true'), target !== 'open');
    result.push({ key, target, controls: interactive, rings, diff });
  }
  await page.close();
  save(join(dir, 'chromium.json'), reference);
  save(join(dir, 'diff.json'), result);
  return { name, errors, steps: result.length,
    failures: result.filter((row) => Object.keys(row.diff).length).length };
}

if (!process.argv[2]) throw new Error('Provide a fresh output directory');
const out = resolve(process.argv[2]);
mkdirSync(out, { recursive: true });
const steps = read(join(here, 'steps.json'));
for (const name of Object.keys(steps)) mkdirSync(join(out, name));
const run = spawnSync('cargo', ['run', '--locked', '-p', 'krate-soft', '--features',
  'krate-native-renderer/script', '--example', 'axdiff', '--', out],
  { cwd: resolve(here, '../../../..'), stdio: 'inherit' });
if (run.error) throw run.error;
if (run.status !== 0) throw new Error('Native capture failed');
const browser = await chromium.launch();
try {
  const pages = [];
  for (const [name, keys] of Object.entries(steps)) pages.push(await check(browser, out, name, keys));
  const summary = { platform: process.platform, arch: process.arch, release: release(),
    chromium: browser.version(), pages };
  save(join(out, 'summary.json'), summary);
  console.log(summary);
  if (pages.some((p) => p.errors.length || p.failures)) process.exitCode = 1;
} finally {
  await browser.close();
}
