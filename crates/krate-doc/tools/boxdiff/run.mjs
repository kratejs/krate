// Runs krate-doc and Chromium over a list of pages and compares them.
//
//   node run.mjs --bin <krate-doc> --out <dir> --fonts fonts.txt --list pages.txt [--png] [--only substring]
//
// pages.txt: one page per line, `<set> <dist dir> <page path> <viewport>
// [<scroll>]`, for example `web /path/to/dist docs/intro/index.html 1280x800`
// or, with the viewport scrolled 600px down, `... 1280x800 0,600`.
// Per page the output directory gets c.json and k.json (the raw element
// reports), result.json (the comparison), and with --png c.png, k.png and
// pix.json. --extra-css adds the same CSS to the page in both engines (for
// experiments such as taking one known gap out of the picture). Nothing is
// recomputed for a page whose result.json exists. --reuse <run dir> takes the
// Chromium report (and screenshot) of a page from an earlier run of the same
// pages instead of capturing it again; only krate-doc and the comparison run.
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { capturePage, launch, parseArgs, parseScroll, parseViewport, serve } from './capture.mjs';
import { comparePage } from './compare.mjs';

const a = parseArgs(process.argv.slice(2));
if (!a.bin || !a.out || !a.list) {
  console.error('usage: run.mjs --bin <krate-doc> --out <dir> --list pages.txt [--fonts fonts.txt] [--png] [--only substring] [--force] [--extra-css file.css] [--reuse <run dir>]');
  process.exit(2);
}
const jobs = fs
  .readFileSync(a.list, 'utf8')
  .split('\n')
  .map((l) => l.trim())
  .filter((l) => l && !l.startsWith('#'))
  .map((l) => {
    const [set, root, page, viewport, scroll] = l.split(/\s+/);
    return { set, root, page, viewport: viewport || '1280x800', scroll: parseScroll(scroll) ? scroll : '' };
  })
  .filter((j) => !a.only || `${j.set}/${j.page}`.includes(a.only));

const CAPTURE_LIMIT_MS = 240000;

export const slug = (j) => `${j.page.replace(/\/?index\.html$/, '').replace(/[^\w.-]+/g, '_') || 'index'}@${j.viewport}${j.scroll ? `+${j.scroll}` : ''}`;

const servers = new Map();
let browser = null;
let failures = 0;
try {
  for (const j of jobs) {
    const dir = path.join(a.out, j.set, slug(j));
    fs.mkdirSync(dir, { recursive: true });
    const resultFile = path.join(dir, 'result.json');
    if (fs.existsSync(resultFile) && !a.force) continue;
    const kJson = path.join(dir, 'k.json');
    const args = ['layout', '--root', j.root, '--page', j.page, '--viewport', j.viewport, '--out', kJson];
    if (process.env.BOXDIFF_SCROLLBARS === 'classic') args.push('--scrollbars', 'classic');
    if (j.scroll) args.push('--scroll', j.scroll);
    if (a.fonts) args.push('--fonts', a.fonts);
    if (a['extra-css']) args.push('--extra-css', a['extra-css']);
    if (a.png) args.push('--png', path.join(dir, 'k.png'));
    const run = spawnSync(a.bin, args, { encoding: 'utf8', timeout: 300000 });
    fs.writeFileSync(path.join(dir, 'k.stderr.txt'), (run.stderr || '') + (run.stdout || ''));
    if (run.status !== 0) {
      failures++;
      const why = run.signal ? `signal ${run.signal}` : `exit ${run.status}`;
      fs.writeFileSync(resultFile, JSON.stringify({ page: j.page, set: j.set, viewport: j.viewport, error: `krate-doc ${why}`, stderr: (run.stderr || '').slice(-2000) }));
      console.log(`${j.set} ${j.page} @${j.viewport}: krate-doc FAILED (${why})`);
      continue;
    }
    const reused = a.reuse ? path.join(a.reuse, j.set, slug(j)) : null;
    let c;
    if (reused && fs.existsSync(path.join(reused, 'c.json'))) {
      c = JSON.parse(fs.readFileSync(path.join(reused, 'c.json'), 'utf8'));
      if (a.png && fs.existsSync(path.join(reused, 'c.png'))) fs.copyFileSync(path.join(reused, 'c.png'), path.join(dir, 'c.png'));
    } else {
      if (!servers.has(j.root)) servers.set(j.root, await serve(j.root, a['extra-css'] ? fs.readFileSync(a['extra-css'], 'utf8') : undefined));
      const origin = `http://127.0.0.1:${servers.get(j.root).port}`;
      // A full-page screenshot of a very tall page can hang the browser for
      // good. Give a capture a limit; past it, close that browser (our own
      // child) and take the boxes again from a fresh one without the image.
      for (const png of a.png ? [path.join(dir, 'c.png'), undefined] : [undefined]) {
        if (!browser) browser = await launch();
        let timer;
        const limit = new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error('capture timed out')), CAPTURE_LIMIT_MS);
        });
        try {
          c = await Promise.race([capturePage(browser, origin, { page: j.page, viewport: parseViewport(j.viewport), png, scroll: parseScroll(j.scroll) }), limit]);
        } catch (e) {
          console.log(`${j.set} ${j.page} @${j.viewport}: ${e.message}${png ? ', retrying without a screenshot' : ''}`);
          await browser.close().catch(() => {});
          browser = null;
          fs.rmSync(path.join(dir, 'c.png'), { force: true });
        } finally {
          clearTimeout(timer);
        }
        if (c) break;
      }
      if (!c) {
        failures++;
        fs.writeFileSync(resultFile, JSON.stringify({ page: j.page, set: j.set, viewport: j.viewport, error: 'chromium capture timed out' }));
        continue;
      }
    }
    fs.writeFileSync(path.join(dir, 'c.json'), JSON.stringify(c));
    const k = JSON.parse(fs.readFileSync(kJson, 'utf8'));
    const r = comparePage(c, k);
    r.set = j.set;
    r.timing = k.timing;
    r.krate_missing = k.missing;
    r.krate_blocked = k.blocked;
    r.png_truncated = k.png_truncated;
    if (a.png && fs.existsSync(path.join(dir, 'c.png'))) {
      const pix = spawnSync(a.bin, ['pixdiff', path.join(dir, 'c.png'), path.join(dir, 'k.png')], { encoding: 'utf8' });
      try {
        r.pixels = JSON.parse(pix.stdout);
      } catch {
        r.pixels = { error: (pix.stderr || '').trim() };
      }
    }
    fs.writeFileSync(resultFile, JSON.stringify(r, null, 1));
    const n = r.compared;
    const p = (v) => (n ? ((100 * v) / n).toFixed(1) : '-');
    console.log(`${j.set} ${j.page} @${j.viewport}${j.scroll ? `+${j.scroll}` : ''}: n=${n} abs ${p(r.abs[1])}/${p(r.abs[3])}/${p(r.abs[10])} rel ${p(r.rel_pos[1])} size ${p(r.size[1])}${r.pixels ? ` pix ${(100 * r.pixels.share).toFixed(1)}%` : ''}${r.tree.same ? '' : ' TREE'}`);
  }
} finally {
  if (browser) await browser.close();
  for (const s of servers.values()) s.server.close();
}
if (failures) console.log(`${failures} page(s) failed in krate-doc`);
