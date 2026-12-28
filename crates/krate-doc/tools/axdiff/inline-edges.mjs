// node crates/krate-doc/tools/axdiff/inline-edges.mjs desktop-evidence [--reference]
// Compare against the local Chromium build at the same CSS coordinates as
// krate-doc. boxdiff uses unhinted subpixel advances and disables LCD text.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { release } from 'node:os';
import { join } from 'node:path';
import { launch } from '../boxdiff/capture.mjs';

const [, , out, flag] = process.argv;
const reference = flag === '--reference';
if (!out || out.startsWith('--') || (flag !== undefined && !reference) || process.argv.length > 4) {
  throw new Error('Usage: node inline-edges.mjs <directory> [--reference]');
}
mkdirSync(out, { recursive: true });
const viewport = { width: 900, height: 800 };
const cases = [
  ['#one', 16, [42, 42.15625, 120, 120.1]],
  ['#pad', 48, [42, 42.15625, 123, 123.1]],
  ['#off', 80, [42.15625]],
  ['.word', 111, [107, 107.1, 108, 108.1, 109]],
];
const scales = [1, 2];
const sha256 = data => createHash('sha256').update(data).digest('hex');

// Rust and the DOM take f32 coordinates. Accept either the round-trip
// decimal spelling of a float or all its digits, without a pixel tolerance.
const key = (dpr, selector, x, y) => [dpr, selector, Math.fround(x), Math.fround(y)].join('\t');

const inputs = [];
for (const dpr of scales) {
  for (const [selector, y, xs] of cases) {
    for (const x of xs) inputs.push({ dpr, selector, x, y });
  }
}
function parse(tsv) {
  const remaining = new Set(inputs.map(p => key(p.dpr, p.selector, p.x, p.y)));
  const rows = [];
  for (const line of tsv.replace(/\r?\n$/, '').split(/\r?\n/)) {
    const fields = line.split('\t');
    assert.equal(fields.length, 7, line);
    const [scale, selector, px, py, hit, left, width] = fields;
    const values = [scale, px, py, left, width];
    assert.ok(values.every(s => s.trim() !== '' && Number.isFinite(Number(s))), line);
    const [dpr, x, y, nativeLeft, nativeWidth] = values.map(Number);
    assert.ok(hit === '0' || hit === '1', line);
    assert.ok(nativeWidth > 0, 'Empty native rectangle: ' + line);
    assert.ok(remaining.delete(key(dpr, selector, x, y)), 'Unexpected or duplicate point: ' + line);
    rows.push({ dpr, selector, x, y, nativeHit: hit === '1', nativeLeft, nativeWidth });
  }
  assert.equal(remaining.size, 0, 'Missing points: ' + [...remaining].join(', '));
  assert.equal(rows.length, 28);
  return rows;
}

async function compare(browser, dpr, rows, html, font) {
  const context = await browser.newContext({ viewport, deviceScaleFactor: dpr, serviceWorkers: 'block' });
  try {
    const url = 'https://inline.krate.test/inline_edges.html';
    const fontUrl = new URL('/fonts/inter.woff2', url).href;
    await context.route('**/*', route => {
      const href = route.request().url();
      if (href === url) return route.fulfill({ contentType: 'text/html; charset=utf-8', body: html });
      if (href === fontUrl) return route.fulfill({ contentType: 'font/woff2', body: font });
      return route.abort();
    });
    const page = await context.newPage();
    await page.goto(url);
    const data = await page.evaluate(async probes => {
      const sizes = ['400 19px Inter', '600 19px Inter', '400 20px Inter', '600 20px Inter'];
      for (const spec of sizes) {
        const faces = await document.fonts.load(spec, 'Paper');
        if (!faces.length || faces.some(face => face.status !== 'loaded')) throw new Error('Missing font ' + spec);
      }
      await document.fonts.ready;
      const results = probes.map(probe => {
        const { selector, x, y } = probe;
        const target = document.querySelector(selector);
        if (!target || document.querySelectorAll(selector).length !== 1) throw new Error('Missing or ambiguous ' + selector);
        const rect = target.getBoundingClientRect();
        if (!(rect.width > 0 && rect.height > 0)) throw new Error('Empty browser rectangle ' + selector);
        const actual = document.elementFromPoint(x, y);
        if (!actual) throw new Error('No element at ' + [x, y].join(', '));
        const chromiumHit = actual === target;
        return { ...probe, chromiumHit,
          chromiumLeft: rect.left, chromiumWidth: rect.width, chromiumTop: rect.top, chromiumHeight: rect.height,
          actual: { tag: actual.localName, id: actual.id, className: actual.className } };
      });
      return { results, scale: devicePixelRatio, width: innerWidth, height: innerHeight };
    }, rows);
    assert.equal(data.scale, dpr);
    assert.equal(data.width, viewport.width);
    assert.equal(data.height, viewport.height);
    // Loaded CSS declarations alone cannot rule out platform font fallback.
    const cdp = await context.newCDPSession(page);
    await cdp.send('DOM.enable');
    await cdp.send('CSS.enable');
    const { root } = await cdp.send('DOM.getDocument', { depth: 0 });
    const fonts = {};
    for (const [selector] of cases) {
      const { nodeId } = await cdp.send('DOM.querySelector', { nodeId: root.nodeId, selector });
      const used = await cdp.send('CSS.getPlatformFontsForNode', { nodeId });
      fonts[selector] = used.fonts;
      assert.ok(used.fonts.length && used.fonts.every(f => f.isCustomFont && f.glyphCount > 0),
        'Unexpected font for ' + selector + ' at ' + dpr + 'x: ' + JSON.stringify(used.fonts));
    }
    return { results: data.results, fonts };
  } finally {
    await context.close();
  }
}

const report = {
  mode: reference ? 'reference' : 'comparison',
  platform: process.platform, arch: process.arch, release: release(), node: process.version,
  sha: process.env.GITHUB_SHA ?? null, viewport, scales,
  launcher: 'boxdiff/capture.mjs',
  fontFlags: ['--font-render-hinting=none', '--enable-font-subpixel-positioning', '--disable-lcd-text'],
  fonts: {}, results: [], errors: [],
};
try {
  const html = readFileSync(new URL('../../tests/it/inline_edges.html', import.meta.url));
  const font = readFileSync(new URL('../../../../packages/base-docs-theme/src/fonts/inter.woff2', import.meta.url));
  report.fontSha256 = sha256(font);
  report.htmlSha256 = sha256(html);
  let points = inputs;
  if (!reference) {
    const tsv = readFileSync(join(out, 'inline-native.tsv'));
    report.tsvSha256 = sha256(tsv);
    points = parse(tsv.toString('utf8'));
  }
  const browser = await launch();
  try {
    report.chromium = browser.version();
    for (const dpr of scales) {
      const { results, fonts } = await compare(browser, dpr, points.filter(row => row.dpr === dpr), html, font);
      report.results.push(...results);
      report.fonts[dpr] = fonts;
    }
  } finally {
    await browser.close();
  }
  assert.equal(report.results.length, 28);
} catch (error) {
  report.errors.push(String(error));
  console.error(error);
}
if (reference) {
  writeFileSync(join(out, 'inline-reference.json'), JSON.stringify(report, null, 2) + '\n');
  console.log('Chromium', report.chromium, report.platform, report.arch, 'font', report.fontSha256);
  for (const dpr of scales) {
    console.log('DPR', dpr, JSON.stringify(report.results.filter(row => row.dpr === dpr)));
  }
} else {
  for (const row of report.results) row.same = row.chromiumHit === row.nativeHit;
  const misses = report.results.filter(row => !row.same);
  report.mismatches = misses.length;
  report.matched = report.results.length - misses.length;
  writeFileSync(join(out, 'inline-comparison.json'), JSON.stringify(report, null, 2) + '\n');
  for (const row of misses) console.error('Inline hit mismatch', JSON.stringify(row));
  console.log('Inline hits against Chromium', report.chromium, report.matched + '/28 matched');
  if (misses.length) process.exitCode = 1;
}
if (report.errors.length) process.exitCode = 1;
