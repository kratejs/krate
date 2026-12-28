// Runs krate-doc and Chromium over a list of pages and compares them.
//
//   node run.mjs --bin <krate-doc> --out <dir> --fonts fonts.txt --list pages.txt [--png] [--scale factor] [--only substring]
//
// pages.txt: one page per line, `<set> <dist dir> <page path> <viewport>
// [<scroll>]`, for example `web /path/to/dist docs/intro/index.html 1280x800`
// or, with the viewport scrolled 600px down, `... 1280x800 0,600`.
// Per page the output directory gets c.json and k.json (the raw element
// reports), result.json (the comparison), and with --png c.png, k.png and
// pix.json. --extra-css adds the same CSS to the page in both engines (for
// experiments such as taking one known gap out of the picture). Nothing is
// recomputed for a page whose result.json exists unless --force or --exact
// is passed. --reuse <run dir> takes the
// Chromium report (and screenshot) of a page from an earlier run of the same
// pages instead of capturing it again; only krate-doc and the comparison run.
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { capturePage, launch, parseArgs, parseScale, parseScroll, parseViewport, serve } from './capture.mjs';
import { comparePage } from './compare.mjs';
import { evaluatePage, evaluateRun, extractThresholdOptions, formatMarkdown, loadThresholds, readResult, readRunDir } from './thresholds.mjs';

const a = parseArgs(process.argv.slice(2));
const scheme = a.scheme ?? 'light';
const scale = parseScale(a.scale);
if (!['light', 'dark'].includes(scheme)) throw new Error('expected --scheme light or dark');
const thresholdSpec = extractThresholdOptions(a);
const thresholdConfig = thresholdSpec.enabled ? loadThresholds(thresholdSpec) : null;
const baselineMap = new Map();
if (thresholdSpec.baseline) {
  for (const row of readRunDir(thresholdSpec.baseline).results) baselineMap.set(row.dir, row);
}
if (a.exact) {
  // A gate must see both current images. An old result or an incomplete
  // capture cannot establish that there are zero differing pixels.
  if (a.reuse) throw new Error('--exact requires a fresh Chromium reference');
  a.png = true;
  a.force = true;
}
if (thresholdConfig) {
  a.png = true;
}
const pixTolerance = a.exact ? 0 : thresholdConfig ? thresholdConfig.tolerance : a.tolerance !== undefined ? Number(a.tolerance) : 16;
if (!Number.isInteger(pixTolerance) || pixTolerance < 0 || pixTolerance > 255) {
  throw new Error(`expected --tolerance to be an integer in [0, 255], got ${pixTolerance}`);
}
if (!a.bin || !a.out || !a.list) {
  console.error('usage: run.mjs --bin <krate-doc> --out <dir> --list pages.txt [--fonts fonts.txt] [--png] [--scheme light|dark] [--scale factor] [--tolerance N] [--exact] [--preset site|strict-component|exact] [--thresholds file.json] [--baseline <dir>] [--only substring] [--force] [--extra-css file.css] [--reuse <run dir>]');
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

if (a.exact && !jobs.length) throw new Error('no pages selected for --exact');
for (const job of jobs) {
  const { width, height } = parseViewport(job.viewport);
  if (![width, height].every(n => Number.isInteger(Math.fround(n * scale)))) {
    throw new Error(`expected a whole number of device pixels for ${job.viewport} at ${scale}x`);
  }
}

const CAPTURE_LIMIT_MS = 240000;

export const slug = (j) => `${j.page.replace(/\/?index\.html$/, '').replace(/[^\w.-]+/g, '_') || 'index'}@${j.viewport}${j.scroll ? `+${j.scroll}` : ''}`;

const servers = new Map();
let browser = null;
let failures = 0;
const collected = [];
const failedResults = [];
try {
  for (const j of jobs) {
    const key = slug(j) + (scheme === 'dark' ? '+dark' : '') + (scale === 1 ? '' : `+${scale}x`);
    const dir = path.join(a.out, j.set, key);
    const dirKey = `${j.set}/${key}`;
    fs.mkdirSync(dir, { recursive: true });
    const resultFile = path.join(dir, 'result.json');
    if (fs.existsSync(resultFile) && !a.force) {
      if (thresholdConfig) {
        const existing = readResult(resultFile);
        existing.dir = dirKey;
        if (existing.error) failedResults.push(existing);
        else collected.push(existing);
      }
      continue;
    }
    if (a.exact) {
      for (const file of ['c.png', 'k.png', 'c.json', 'k.json', 'result.json']) fs.rmSync(path.join(dir, file), { force: true });
    }
    const kJson = path.join(dir, 'k.json');
    const args = ['layout', '--root', j.root, '--page', j.page, '--viewport', j.viewport, '--out', kJson, '--scheme', scheme];
    if (process.env.BOXDIFF_SCROLLBARS === 'classic') args.push('--scrollbars', 'classic');
    if (j.scroll) args.push('--scroll', j.scroll);
    if (scale !== 1) args.push('--scale', String(scale));
    if (a.fonts) args.push('--fonts', a.fonts);
    if (a['extra-css']) args.push('--extra-css', a['extra-css']);
    if (a.png) args.push('--png', path.join(dir, 'k.png'));
    const run = spawnSync(a.bin, args, { encoding: 'utf8', timeout: 300000 });
    fs.writeFileSync(path.join(dir, 'k.stderr.txt'), (run.stderr || '') + (run.stdout || ''));
    if (run.status !== 0) {
      failures++;
      const why = run.signal ? `signal ${run.signal}` : `exit ${run.status}`;
      const errResult = { page: j.page, set: j.set, viewport: j.viewport, scale, error: `krate-doc ${why}`, stderr: (run.stderr || '').slice(-2000) };
      fs.writeFileSync(resultFile, JSON.stringify(errResult));
      failedResults.push({ ...errResult, dir: dirKey });
      console.log(`${j.set} ${j.page} @${j.viewport}: krate-doc FAILED (${why})`);
      continue;
    }
    const reused = a.reuse ? path.join(a.reuse, j.set, key) : null;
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
          c = await Promise.race([capturePage(browser, origin, { scheme, scale, root: j.root, page: j.page, viewport: parseViewport(j.viewport), png, scroll: parseScroll(j.scroll) }), limit]);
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
        const errResult = { page: j.page, set: j.set, viewport: j.viewport, error: 'chromium capture timed out' };
        fs.writeFileSync(resultFile, JSON.stringify(errResult));
        failedResults.push({ ...errResult, dir: dirKey });
        continue;
      }
    }
    fs.writeFileSync(path.join(dir, 'c.json'), JSON.stringify(c));
    const k = JSON.parse(fs.readFileSync(kJson, 'utf8'));
    if ((c.scale ?? 1) !== scale || Math.fround(k.scale ?? 1) !== scale) {
      throw new Error(`scale mismatch for ${key}, expected ${scale}x from both engines`);
    }
    const r = comparePage(c, k);
    if (scale !== 1) r.scale = scale;
    r.set = j.set;
    r.scheme = scheme;
    r.chromium_version = c.version;
    r.timing = k.timing;
    r.krate_missing = k.missing;
    r.krate_blocked = k.blocked;
    r.chromium_failed_requests = c.failed_requests.length;
    r.chromium_blocked_script_preloads = c.blocked_script_preloads?.length ?? 0;
    r.png_truncated = k.png_truncated;
    if (c.screenshot_error) r.screenshot_error = c.screenshot_error;
    if (a.png && fs.existsSync(path.join(dir, 'c.png'))) {
      const args = ['pixdiff', path.join(dir, 'c.png'), path.join(dir, 'k.png')];
      if (pixTolerance !== 16 || a.exact) args.push('--tolerance', String(pixTolerance));
      const pix = spawnSync(a.bin, args, { encoding: 'utf8' });
      try {
        if (pix.status !== 0) throw new Error('pixel comparison failed');
        r.pixels = JSON.parse(pix.stdout);
      } catch {
        r.pixels = { error: (pix.stderr || '').trim() };
      }
    }
    if (a.exact) {
      const reasons = [];
      if (c.screenshot_error || !r.pixels || r.pixels.error || r.pixels.tolerance !== 0) reasons.push('incomplete image comparison');
      else if (r.pixels.differing !== 0) reasons.push(`${r.pixels.differing} different pixels`);
      if (k.png_truncated) reasons.push('native image truncated');
      if (c.failed_requests.length || k.missing.length || k.blocked.length) reasons.push('resource load failed');
      r.exact = { pass: !reasons.length, reasons };
      if (reasons.length) {
        failures++;
        console.error(`${j.page} @${j.viewport}: ${reasons.join(', ')}`);
      }
    }
    if (thresholdConfig) {
      const pageVerdict = evaluatePage({ ...r, dir: dirKey }, thresholdConfig, baselineMap.get(dirKey));
      r.thresholds = { preset: thresholdConfig.name, pass: pageVerdict.pass, violations: pageVerdict.violations, baselineDiff: pageVerdict.baselineDiff };
      if (!pageVerdict.pass) {
        console.error(`${dirKey}: THRESHOLD FAIL: ${pageVerdict.violations.join('; ')}`);
      }
    }
    collected.push({ ...r, dir: dirKey });
    fs.writeFileSync(resultFile, JSON.stringify(r, null, 1));
    const n = r.compared;
    const p = (v) => (n ? ((100 * v) / n).toFixed(1) : '-');
    console.log(`${j.set} ${j.page} @${j.viewport}${j.scroll ? `+${j.scroll}` : ''}: n=${n} abs ${p(r.abs[1])}/${p(r.abs[3])}/${p(r.abs[10])} rel ${p(r.rel_pos[1])} size ${p(r.size[1])}${r.pixels ? ` pix ${(100 * r.pixels.share).toFixed(1)}%` : ''}${r.tree.same ? '' : ' TREE'}`);
  }
} finally {
  if (browser) await browser.close();
  for (const s of servers.values()) s.server.close();
}
if (thresholdConfig) {
  const baselineList = thresholdSpec.baseline ? [...baselineMap.values()] : null;
  const gate = evaluateRun(collected, failedResults, thresholdConfig, baselineList);
  fs.writeFileSync(path.join(a.out, 'thresholds.json'), JSON.stringify(gate, null, 2) + '\n');
  console.log('\n' + formatMarkdown(gate));
  if (!gate.pass) process.exitCode = 1;
}
if (failures) {
  console.error(`${failures} page comparison(s) failed`);
  if (a.exact) process.exitCode = 1;
}
