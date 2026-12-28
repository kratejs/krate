import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { PROPS } from './props.mjs';
import {
  evaluatePage,
  evaluateRun,
  formatMarkdown,
  loadThresholds,
  PRESETS,
  readResult,
  validateThresholds,
} from './thresholds.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));

function makeProps() {
  const out = {};
  for (const p of PROPS) out[p] = { differ: 0, pairs: [] };
  return out;
}

function makeResult(overrides = {}) {
  const compared = overrides.compared ?? 100;
  const width = overrides.width ?? 1000;
  const height = overrides.height ?? 1000;
  const differing = overrides.differing ?? 1000;
  const total = width * height;
  const share = overrides.share ?? differing / total;
  return {
    dir: overrides.dir ?? 'web/index@1280x800',
    set: overrides.set ?? 'web',
    page: overrides.page ?? 'index.html',
    viewport: { width: 1280, height: 800 },
    elements: { chromium: compared, krate: compared, paired: compared },
    tree: { same: overrides.treeSame ?? true, breaks: [], unpaired: { chromium: 0, krate: 0 } },
    excluded: { not_rendered: 0, display_contents: 0, inside_svg: 0, empty_inline: 0 },
    compared,
    abs: { 1: overrides.abs1 ?? compared, 3: compared, 10: compared },
    rel_pos: { 1: overrides.local1 ?? compared, 3: compared, 10: compared },
    size: { 1: overrides.size1 ?? compared, 3: compared, 10: compared },
    local: { 1: overrides.local1 ?? compared, 3: compared, 10: compared },
    first: null,
    render_differs: overrides.renderDiffers ?? 0,
    mismatch_1px: { total: 0, inherited: 0, shifted: 0, width: 0, height: 0, both: 0, render: 0 },
    causes: { total: 0, text_width: 0, text_height: 0, text_both: 0, replaced: 0, control: 0, box: 0, render: 0, position: 0 },
    document: { chromium: { width, height }, krate: { width, height } },
    props: makeProps(),
    prop_compared: compared,
    groups: [],
    chromium_failed_requests: 0,
    krate_missing: overrides.missing ?? [],
    krate_blocked: overrides.blocked ?? [],
    png_truncated: overrides.truncated ?? false,
    screenshot_error: overrides.screenshotError,
    timing: { parse_ms: 1, style_ms: 1, layout_ms: 1, paint_ms: 2, peak_rss_kb: 10240 },
    pixels: overrides.pixels !== undefined
      ? overrides.pixels
      : {
          a: overrides.a ?? [width, height],
          b: overrides.b ?? [width, height],
          tolerance: overrides.tolerance ?? 16,
          differing,
          share,
          share_common_area: overrides.shareCommon ?? share,
        },
  };
}

test('built-in presets validate cleanly and invalid configs are rejected', () => {
  for (const name of Object.keys(PRESETS)) {
    const cfg = loadThresholds({ preset: name });
    assert.equal(cfg.name, name);
  }
  assert.throws(() => loadThresholds({ preset: 'unknown' }), /unknown visual threshold preset/);
  assert.throws(() => validateThresholds({ ...loadThresholds({ preset: 'site' }), tolerance: -1 }), /tolerance/);
  assert.throws(() => loadThresholds({ preset: 'site', overrides: { maxPixelDiffShare: 1.5 } }), /\[0, 1\]/);
  assert.throws(() => loadThresholds({ preset: 'site', overrides: { maxDifferingPixels: -3 } }), /non-negative integer/);
});

test('strict-component passes within budget and fails on pixel, layout, dimension or tree violations', () => {
  const cfg = loadThresholds({ preset: 'strict-component' });
  const good = makeResult({ differing: 2000, abs1: 99, local1: 99, size1: 99 }); // 0.2%
  assert.equal(evaluatePage(good, cfg).pass, true);

  const highPixels = makeResult({ differing: 15000 }); // 1.5% > 1.0%
  const pixEval = evaluatePage(highPixels, cfg);
  assert.equal(pixEval.pass, false);
  assert.match(pixEval.violations[0], /pixel diff share/);

  const badLayout = makeResult({ abs1: 95, local1: 95 });
  const layoutEval = evaluatePage(badLayout, cfg);
  assert.equal(layoutEval.pass, false);
  assert.ok(layoutEval.violations.some((v) => v.includes('abs 1px box match')));
  assert.ok(layoutEval.violations.some((v) => v.includes('local 1px box match')));

  const badDims = makeResult({ a: [1000, 1000], b: [1000, 1004] });
  const dimEval = evaluatePage(badDims, cfg);
  assert.equal(dimEval.pass, false);
  assert.ok(dimEval.violations.some((v) => v.includes('image dimensions differ')));

  const badTree = makeResult({ treeSame: false });
  const treeEval = evaluatePage(badTree, cfg);
  assert.equal(treeEval.pass, false);
  assert.ok(treeEval.violations.some((v) => v.includes('element tree differs')));

  const wrongTol = makeResult({ tolerance: 32 });
  const tolEval = evaluatePage(wrongTol, cfg);
  assert.equal(tolEval.pass, false);
  assert.ok(tolEval.violations.some((v) => v.includes('pixdiff tolerance')));

  const browserFailure = evaluatePage({ ...makeResult(), chromium_failed_requests: 1 }, cfg);
  assert.equal(browserFailure.pass, false);
  assert.ok(browserFailure.violations.some((v) => v.includes('chromium=1')));

  const missingAsset = makeResult({ missing: ['/img/a.png'], truncated: true });
  const assetEval = evaluatePage(missingAsset, cfg);
  assert.equal(assetEval.pass, false);
  assert.ok(assetEval.violations.some((v) => v.includes('truncated')));
  assert.ok(assetEval.violations.some((v) => v.includes('resource load failed')));
});

test('cached pages use the original capture and fail closed without resource evidence', (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'boxdiff-cache-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'result.json');
  const result = makeResult();
  delete result.chromium_failed_requests;
  fs.writeFileSync(file, JSON.stringify(result));
  const cfg = loadThresholds({ preset: 'strict-component' });
  assert.equal(evaluatePage(readResult(file), cfg).pass, false);
  const capture = path.join(dir, 'c.json');
  fs.writeFileSync(capture, JSON.stringify({ failed_requests: ['404 missing.css'] }));
  assert.equal(evaluatePage(readResult(file), cfg).pass, false);
  fs.writeFileSync(capture, JSON.stringify({ failed_requests: [] }));
  assert.equal(evaluatePage(readResult(file), cfg).pass, true);
});

test('per-page overrides tighten or relax individual routes without weakening defaults', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'boxdiff-thresh-'));
  try {
    const file = path.join(dir, 'thresholds.json');
    fs.writeFileSync(file, JSON.stringify({
      extends: 'strict-component',
      pages: {
        'web/noisy@1280x800': { maxPixelDiffShare: 0.03, maxPixelDiffCommonShare: 0.03 },
        'web/hero@1280x800': { maxDifferingPixels: 50 },
      },
    }));
    const cfg = loadThresholds({ file });
    assert.equal(evaluatePage(makeResult({ dir: 'web/noisy@1280x800', differing: 25000 }), cfg).pass, true);
    assert.equal(evaluatePage(makeResult({ dir: 'web/other@1280x800', differing: 25000 }), cfg).pass, false);
    assert.equal(evaluatePage(makeResult({ dir: 'web/hero@1280x800', differing: 50 }), cfg).pass, true);
    assert.equal(evaluatePage(makeResult({ dir: 'web/hero@1280x800', differing: 51 }), cfg).pass, false);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('baseline regression checks catch pixel increases, lost boxes, tree breaks and missing pages', () => {
  const cfg = loadThresholds({ preset: 'site' });
  const baseA = makeResult({ dir: 'web/a@1280x800', differing: 1000, abs1: 100, local1: 100 });
  const baseB = makeResult({ dir: 'web/b@1280x800', differing: 1000, abs1: 100, local1: 100 });

  // Equal or improved candidate passes.
  const okRun = evaluateRun(
    [makeResult({ dir: 'web/a@1280x800', differing: 900 }), makeResult({ dir: 'web/b@1280x800', differing: 1020 })],
    [],
    cfg,
    [baseA, baseB],
  );
  assert.equal(okRun.pass, true);

  // Pixel count increase above +50 regresses even when absolute share is still tiny.
  const pixReg = evaluateRun(
    [makeResult({ dir: 'web/a@1280x800', differing: 1060 }), baseB],
    [],
    cfg,
    [baseA, baseB],
  );
  assert.equal(pixReg.pass, false);
  assert.ok(pixReg.page_failures[0].violations.some((v) => v.includes('differing pixels increased by +60')));

  // Dropping one 1px box match fails with default maxBoxShareRegression=0.
  const boxReg = evaluateRun(
    [makeResult({ dir: 'web/a@1280x800', differing: 1000, abs1: 99, local1: 100 }), baseB],
    [],
    cfg,
    [baseA, baseB],
  );
  assert.equal(boxReg.pass, false);
  assert.ok(boxReg.page_failures[0].violations.some((v) => v.includes('abs 1px box match dropped')));

  // Missing page from baseline fails the run.
  const missingPage = evaluateRun([baseA], [], cfg, [baseA, baseB]);
  assert.equal(missingPage.pass, false);
  assert.ok(missingPage.violations.some((v) => v.includes('missing page web/b@1280x800')));

  // Empty run fails.
  const emptyRun = evaluateRun([], [], cfg);
  assert.equal(emptyRun.pass, false);
  assert.ok(emptyRun.violations.includes('no pages evaluated'));
});

test('CLI thresholds.mjs and report.mjs enforce pass/fail exit codes on run directories', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'boxdiff-cli-'));
  try {
    const writeRun = (name, result) => {
      const pageDir = path.join(dir, name, 'web', 'home@1280x800');
      fs.mkdirSync(pageDir, { recursive: true });
      fs.writeFileSync(path.join(pageDir, 'result.json'), JSON.stringify(result));
      return path.join(dir, name);
    };
    const baseDir = writeRun('base', makeResult({ dir: 'web/home@1280x800', differing: 500 }));
    const passDir = writeRun('pass', makeResult({ dir: 'web/home@1280x800', differing: 510 }));
    const failDir = writeRun('fail', makeResult({ dir: 'web/home@1280x800', differing: 20000 }));
    const gateOut = path.join(dir, 'gate.json');

    const ok = spawnSync(
      process.execPath,
      [path.join(HERE, 'thresholds.mjs'), passDir, '--preset', 'strict-component', '--baseline', baseDir, '--out', gateOut],
      { encoding: 'utf8' },
    );
    assert.equal(ok.status, 0, ok.stderr);
    assert.match(ok.stdout, /PASS/);
    assert.equal(JSON.parse(fs.readFileSync(gateOut, 'utf8')).pass, true);

    const bad = spawnSync(
      process.execPath,
      [path.join(HERE, 'thresholds.mjs'), failDir, '--preset', 'strict-component', '--baseline', baseDir, '--json'],
      { encoding: 'utf8' },
    );
    assert.equal(bad.status, 1);
    const parsed = JSON.parse(bad.stdout);
    assert.equal(parsed.pass, false);
    assert.ok(parsed.page_failures.length === 1);

    const repFail = spawnSync(
      process.execPath,
      [path.join(HERE, 'report.mjs'), failDir, '--preset', 'strict-component', '--enforce'],
      { encoding: 'utf8' },
    );
    assert.equal(repFail.status, 1);
    assert.match(repFail.stdout, /Visual regression thresholds/);
    const summary = JSON.parse(fs.readFileSync(path.join(failDir, 'summary.json'), 'utf8'));
    assert.equal(summary.thresholds.pass, false);

    const md = formatMarkdown(parsed);
    assert.match(md, /Failing pages:/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
