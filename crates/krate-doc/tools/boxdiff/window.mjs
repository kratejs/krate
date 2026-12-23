// What the window shows against Chromium, viewport only: for each page a
// Chromium screenshot, a capture of the krate-view window painted with
// tiles and one painted with GPUI primitives, and the document's own raster.
// Needs an X display (DISPLAY) for the viewer.
//
//   node window.mjs --view <krate-view> --doc <krate-doc> --out <dir> \
//     --list pages.txt [--fonts fonts.txt] [--only substring]
//
// pages.txt has one page per line: "<set> <dist dir> <page> <viewport>".
// Writes <out>/<set>/<page>/{chromium,tiles,prims,document}.png,
// <out>/window.json and a Markdown table on standard output. A pixel
// differs when a channel is more than 16 levels apart (pixdiff's default);
// the columns named "exact" count every difference.
import fs from 'node:fs';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { serve, launch, pagePath, parseArgs, parseViewport } from './capture.mjs';

const LIMIT_MS = 120000;

function slug(page) {
  return page.replace(/\/index\.html$/, '').replace(/\.html$/, '').replace(/[^a-zA-Z0-9]+/g, '_') || 'index';
}

async function chromiumShot(browser, origin, page, viewport, png) {
  const context = await browser.newContext({ javaScriptEnabled: false, viewport, deviceScaleFactor: 1, colorScheme: 'light' });
  try {
    const tab = await context.newPage();
    await tab.goto(origin + pagePath(page), { waitUntil: 'load', timeout: LIMIT_MS });
    for (let i = 0; i < 200; i++) {
      if (await tab.evaluate(() => document.fonts.status === 'loaded')) break;
      await tab.waitForTimeout(25);
    }
    // Both sides are compared at the end state of finite animations.
    await tab.evaluate(() => {
      for (const a of document.getAnimations()) {
        try {
          a.finish();
        } catch {
          a.cancel();
        }
      }
    });
    await tab.waitForTimeout(100);
    await tab.screenshot({ path: png, fullPage: false, animations: 'disabled', timeout: LIMIT_MS });
  } finally {
    await context.close();
  }
}

// Runs the viewer on one page and sends it the lines; resolves with the
// replies, one per line.
function viewer(bin, dist, page, viewport, fonts, lines) {
  return new Promise((resolve, reject) => {
    const env = { ...process.env };
    if (fonts) env.KRATE_RENDER_FONTS = fonts;
    const child = spawn(
      bin,
      [dist, page, '--size', `${viewport.width}x${viewport.height}`, '--undecorated', '--scheme', 'light', '--paint', 'tiles'],
      { env, stdio: ['pipe', 'pipe', 'ignore'] },
    );
    const timer = setTimeout(() => {
      child.kill('SIGKILL');
      reject(new Error('the viewer took too long'));
    }, LIMIT_MS);
    const replies = [];
    let buffer = '';
    child.stdout.on('data', (chunk) => {
      buffer += chunk;
      let at;
      while ((at = buffer.indexOf('\n')) >= 0) {
        const line = buffer.slice(0, at);
        buffer = buffer.slice(at + 1);
        if (line.startsWith('ok') || line.startsWith('err')) replies.push(line);
      }
    });
    child.on('error', (e) => {
      clearTimeout(timer);
      reject(e);
    });
    child.on('exit', () => {
      clearTimeout(timer);
      resolve(replies);
    });
    child.stdin.write(lines.join('\n') + '\nquit\n');
  });
}

function pixdiff(doc, a, b, tolerance) {
  try {
    return JSON.parse(execFileSync(doc, ['pixdiff', a, b, '--tolerance', String(tolerance)], { encoding: 'utf8' }));
  } catch (e) {
    return { error: String(e.message || e).split('\n')[0] };
  }
}

const percent = (r) => (r.error ? 'error' : (r.share * 100).toFixed(2));
const count = (r) => (r.error ? 'error' : String(r.differing));

async function main() {
  const a = parseArgs(process.argv.slice(2));
  if (!a.view || !a.doc || !a.out || !a.list) {
    console.error('usage: window.mjs --view <krate-view> --doc <krate-doc> --out <dir> --list pages.txt [--fonts fonts.txt] [--only substring]');
    process.exit(2);
  }
  const pages = fs
    .readFileSync(a.list, 'utf8')
    .split('\n')
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith('#'))
    .map((l) => {
      const [set, dist, page, viewport] = l.split(/\s+/);
      return { set, dist, page, viewport: parseViewport(viewport || '1280x800') };
    })
    .filter((p) => !a.only || `${p.set}/${p.page}`.includes(a.only));
  const servers = new Map();
  const browser = await launch();
  const results = [];
  try {
    for (const p of pages) {
      if (!servers.has(p.dist)) servers.set(p.dist, await serve(p.dist));
      const origin = `http://127.0.0.1:${servers.get(p.dist).port}`;
      const dir = path.join(a.out, p.set, slug(p.page));
      fs.mkdirSync(dir, { recursive: true });
      const png = (name) => path.join(dir, `${name}.png`);
      const row = { set: p.set, page: p.page };
      try {
        await chromiumShot(browser, origin, p.page, p.viewport, png('chromium'));
        const replies = await viewer(a.view, p.dist, p.page, p.viewport, a.fonts, [
          'wait',
          'settle',
          `capture ${png('tiles')}`,
          `png ${png('document')}`,
          'mode prims',
          `capture ${png('prims')}`,
          'stats',
        ]);
        const failed = replies.find((r) => r.startsWith('err'));
        if (failed) throw new Error(failed);
        row.stats = replies[replies.length - 2] || '';
        row.tiles = pixdiff(a.doc, png('chromium'), png('tiles'), 16);
        row.prims = pixdiff(a.doc, png('chromium'), png('prims'), 16);
        row.tiles_vs_document = pixdiff(a.doc, png('tiles'), png('document'), 0);
        row.prims_vs_tiles = pixdiff(a.doc, png('prims'), png('tiles'), 16);
        row.prims_vs_tiles_exact = pixdiff(a.doc, png('prims'), png('tiles'), 0);
      } catch (e) {
        row.error = String(e.message || e).split('\n')[0];
      }
      results.push(row);
      console.error(`${p.set}/${p.page}: ${row.error || `tiles ${percent(row.tiles)}% prims ${percent(row.prims)}%`}`);
    }
  } finally {
    await browser.close();
    for (const s of servers.values()) s.server.close();
  }
  fs.writeFileSync(path.join(a.out, 'window.json'), JSON.stringify(results, null, 1));
  console.log('| Page | Chromium vs tiles (%) | Chromium vs primitives (%) | Tiles vs document, exact (pixels) | Primitives vs tiles (%) | Primitives vs tiles, exact (%) |');
  console.log('| --- | --- | --- | --- | --- | --- |');
  for (const r of results) {
    const name = `${r.set}/${r.page}`;
    if (r.error) {
      console.log(`| ${name} | ${r.error} | | | | |`);
      continue;
    }
    console.log(
      `| ${name} | ${percent(r.tiles)} | ${percent(r.prims)} | ${count(r.tiles_vs_document)} | ${percent(r.prims_vs_tiles)} | ${percent(r.prims_vs_tiles_exact)} |`,
    );
  }
}

await main();
