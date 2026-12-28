// Meaningful Chromium visual regression thresholds for boxdiff runs.
//
// Evaluates pixel fidelity, layout box fidelity, element tree parity, capture
// integrity and optional baseline-relative regressions across a boxdiff run.
//
//   node thresholds.mjs <run-dir> [--preset site|strict-component|exact]
//     [--thresholds file.json] [--baseline <baseline-run-dir>]
//     [--viewport WxH] [--tolerance N] [--max-pixel-share F]
//     [--max-differing-pixels N] [--min-abs-1px F] [--min-local-1px F]
//     [--max-pixel-share-regression F] [--max-differing-pixels-regression N]
//     [--out gate.json] [--json]
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const DEFAULT_BASELINE_LIMITS = {
  maxPixelShareRegression: 0.001,
  maxDifferingPixelsRegression: 50,
  maxBoxShareRegression: 0,
  forbidNewTreeMismatch: true,
  forbidMissingPages: true,
};

export const PRESETS = {
  exact: {
    name: 'exact',
    tolerance: 0,
    requireTreeSame: true,
    requireSameDimensions: true,
    requireCleanResources: true,
    page: {
      maxPixelDiffShare: 0,
      maxPixelDiffCommonShare: 0,
      maxDifferingPixels: 0,
      maxRenderDiffers: 0,
    },
    aggregate: {
      maxPixelDiffShare: 0,
      maxDifferingPixels: 0,
      maxTreeMismatches: 0,
      maxRenderDiffers: 0,
    },
    baseline: {
      maxPixelShareRegression: 0,
      maxDifferingPixelsRegression: 0,
      maxBoxShareRegression: 0,
      forbidNewTreeMismatch: true,
      forbidMissingPages: true,
    },
    pages: {},
  },
  // Focused fixtures, repros and single-view desktop pages where font
  // antialiasing or minor subpixel differences can exist against Chromium.
  'strict-component': {
    name: 'strict-component',
    tolerance: 16,
    requireTreeSame: true,
    requireSameDimensions: true,
    requireCleanResources: true,
    page: {
      maxPixelDiffShare: 0.01,
      maxPixelDiffCommonShare: 0.01,
      minAbs1pxShare: 0.98,
      minLocal1pxShare: 0.98,
      minSize1pxShare: 0.98,
      maxRenderDiffers: 0,
    },
    aggregate: {
      maxPixelDiffShare: 0.005,
      minAbs1pxShare: 0.99,
      minLocal1pxShare: 0.99,
      maxTreeMismatches: 0,
      maxRenderDiffers: 0,
    },
    baseline: {
      maxPixelShareRegression: 0.001,
      maxDifferingPixelsRegression: 25,
      maxBoxShareRegression: 0,
      forbidNewTreeMismatch: true,
      forbidMissingPages: true,
    },
    pages: {},
  },
  // Multi-page site comparisons calibrated from the 600-view docs baseline
  // (0.12% aggregate pixels > 16, 99.99% boxes within 1px, 600/600 trees).
  site: {
    name: 'site',
    tolerance: 16,
    requireTreeSame: true,
    requireSameDimensions: true,
    requireCleanResources: true,
    page: {
      maxPixelDiffShare: 0.05,
      maxPixelDiffCommonShare: 0.05,
      minLocal1pxShare: 0.95,
      maxRenderDiffers: 0,
    },
    aggregate: {
      maxPixelDiffShare: 0.005,
      minAbs1pxShare: 0.99,
      minLocal1pxShare: 0.99,
      maxTreeMismatches: 0,
      maxRenderDiffers: 0,
    },
    baseline: { ...DEFAULT_BASELINE_LIMITS },
    pages: {},
  },
};

const SHARE_KEYS = new Set([
  'maxPixelDiffShare',
  'maxPixelDiffCommonShare',
  'minAbs1pxShare',
  'minLocal1pxShare',
  'minSize1pxShare',
  'maxPixelShareRegression',
  'maxBoxShareRegression',
]);

const COUNT_KEYS = new Set([
  'maxDifferingPixels',
  'maxRenderDiffers',
  'maxTreeMismatches',
  'maxDifferingPixelsRegression',
]);

const BOOL_KEYS = new Set([
  'requireTreeSame',
  'requireSameDimensions',
  'requireCleanResources',
  'forbidNewTreeMismatch',
  'forbidMissingPages',
]);

const PAGE_LIMIT_KEYS = new Set([
  'maxPixelDiffShare',
  'maxPixelDiffCommonShare',
  'maxDifferingPixels',
  'minAbs1pxShare',
  'minLocal1pxShare',
  'minSize1pxShare',
  'maxRenderDiffers',
  'requireTreeSame',
  'requireSameDimensions',
  'requireCleanResources',
]);

const AGGREGATE_LIMIT_KEYS = new Set([
  'maxPixelDiffShare',
  'maxDifferingPixels',
  'minAbs1pxShare',
  'minLocal1pxShare',
  'minSize1pxShare',
  'maxTreeMismatches',
  'maxRenderDiffers',
]);

const BASELINE_LIMIT_KEYS = new Set([
  'maxPixelShareRegression',
  'maxDifferingPixelsRegression',
  'maxBoxShareRegression',
  'forbidNewTreeMismatch',
  'forbidMissingPages',
]);

function clonePreset(name) {
  const base = PRESETS[name];
  if (!base) {
    throw new Error(`unknown visual threshold preset ${JSON.stringify(name)} (expected one of: ${Object.keys(PRESETS).join(', ')})`);
  }
  return {
    ...base,
    page: { ...base.page },
    aggregate: { ...base.aggregate },
    baseline: { ...base.baseline },
    pages: {},
  };
}

function validateBucket(bucket, allowed, label) {
  if (bucket === undefined) return;
  if (!bucket || typeof bucket !== 'object' || Array.isArray(bucket)) {
    throw new Error(`${label} must be an object`);
  }
  for (const [key, value] of Object.entries(bucket)) {
    if (value === undefined) continue;
    if (!allowed.has(key)) throw new Error(`unknown threshold key ${label}.${key}`);
    if (SHARE_KEYS.has(key)) {
      if (typeof value !== 'number' || !Number.isFinite(value) || value < 0 || value > 1) {
        throw new Error(`${label}.${key} must be a number in [0, 1], got ${value}`);
      }
    } else if (COUNT_KEYS.has(key)) {
      if (typeof value !== 'number' || !Number.isInteger(value) || value < 0) {
        throw new Error(`${label}.${key} must be a non-negative integer, got ${value}`);
      }
    } else if (BOOL_KEYS.has(key)) {
      if (typeof value !== 'boolean') {
        throw new Error(`${label}.${key} must be a boolean, got ${value}`);
      }
    }
  }
}

export function validateThresholds(config) {
  if (!config || typeof config !== 'object' || Array.isArray(config)) {
    throw new Error('thresholds config must be an object');
  }
  if (!Number.isInteger(config.tolerance) || config.tolerance < 0 || config.tolerance > 255) {
    throw new Error(`tolerance must be an integer in [0, 255], got ${config.tolerance}`);
  }
  for (const key of ['requireTreeSame', 'requireSameDimensions', 'requireCleanResources']) {
    if (typeof config[key] !== 'boolean') {
      throw new Error(`${key} must be a boolean`);
    }
  }
  validateBucket(config.page, PAGE_LIMIT_KEYS, 'page');
  validateBucket(config.aggregate, AGGREGATE_LIMIT_KEYS, 'aggregate');
  validateBucket(config.baseline, BASELINE_LIMIT_KEYS, 'baseline');
  if (config.pages !== undefined) {
    if (!config.pages || typeof config.pages !== 'object' || Array.isArray(config.pages)) {
      throw new Error('pages overrides must be an object keyed by "<set>/<page>"');
    }
    for (const [pageKey, override] of Object.entries(config.pages)) {
      validateBucket(override, PAGE_LIMIT_KEYS, `pages.${pageKey}`);
    }
  }
  return config;
}

function parseNumberFlag(value, label) {
  const n = Number(value);
  if (!Number.isFinite(n)) throw new Error(`${label} must be a finite number, got ${value}`);
  return n;
}

function mergeConfig(base, patch) {
  const next = {
    ...base,
    page: { ...base.page, ...patch.page },
    aggregate: { ...base.aggregate, ...patch.aggregate },
    baseline: { ...base.baseline, ...patch.baseline },
    pages: { ...base.pages },
  };
  for (const key of ['name', 'tolerance', 'requireTreeSame', 'requireSameDimensions', 'requireCleanResources']) {
    if (patch[key] !== undefined) next[key] = patch[key];
  }
  if (patch.pages) {
    for (const [k, v] of Object.entries(patch.pages)) {
      next.pages[k] = { ...next.pages[k], ...v };
    }
  }
  return next;
}

export function loadThresholds({ preset, file, overrides = {} } = {}) {
  let fileData = null;
  if (file) {
    fileData = JSON.parse(fs.readFileSync(file, 'utf8'));
    if (!fileData || typeof fileData !== 'object' || Array.isArray(fileData)) {
      throw new Error(`invalid threshold config in ${file}`);
    }
  }
  const baseName = preset || fileData?.extends || 'strict-component';
  let config = clonePreset(baseName);
  if (fileData) {
    config = mergeConfig(config, fileData);
    if (!preset && !fileData.name) config.name = path.basename(file);
  }
  if (overrides.tolerance !== undefined) {
    config.tolerance = parseNumberFlag(overrides.tolerance, '--tolerance');
  }
  const pagePatch = {};
  const aggPatch = {};
  const basePatch = {};
  if (overrides.maxPixelDiffShare !== undefined) {
    const v = parseNumberFlag(overrides.maxPixelDiffShare, '--max-pixel-share');
    pagePatch.maxPixelDiffShare = v;
    pagePatch.maxPixelDiffCommonShare = v;
    aggPatch.maxPixelDiffShare = v;
  }
  if (overrides.maxDifferingPixels !== undefined) {
    const v = parseNumberFlag(overrides.maxDifferingPixels, '--max-differing-pixels');
    pagePatch.maxDifferingPixels = v;
  }
  if (overrides.minAbs1pxShare !== undefined) {
    const v = parseNumberFlag(overrides.minAbs1pxShare, '--min-abs-1px');
    pagePatch.minAbs1pxShare = v;
    aggPatch.minAbs1pxShare = v;
  }
  if (overrides.minLocal1pxShare !== undefined) {
    const v = parseNumberFlag(overrides.minLocal1pxShare, '--min-local-1px');
    pagePatch.minLocal1pxShare = v;
    aggPatch.minLocal1pxShare = v;
  }
  if (overrides.maxPixelShareRegression !== undefined) {
    basePatch.maxPixelShareRegression = parseNumberFlag(overrides.maxPixelShareRegression, '--max-pixel-share-regression');
  }
  if (overrides.maxDifferingPixelsRegression !== undefined) {
    basePatch.maxDifferingPixelsRegression = parseNumberFlag(overrides.maxDifferingPixelsRegression, '--max-differing-pixels-regression');
  }
  config = mergeConfig(config, { page: pagePatch, aggregate: aggPatch, baseline: basePatch });
  return validateThresholds(config);
}

// Older comparisons kept browser failures only in the adjacent capture.
export function readResult(file) {
  const result = JSON.parse(fs.readFileSync(file, 'utf8'));
  if (!result.error && result.chromium_failed_requests == null) {
    const capture = path.join(path.dirname(file), 'c.json');
    if (fs.existsSync(capture)) {
      result.chromium_failed_requests = JSON.parse(fs.readFileSync(capture, 'utf8')).failed_requests?.length;
    }
  }
  return result;
}

export function readRunDir(runDir, { viewport = null } = {}) {
  const results = [];
  const failed = [];
  if (!fs.existsSync(runDir)) throw new Error(`run directory does not exist: ${runDir}`);
  for (const set of fs.readdirSync(runDir).sort()) {
    const setDir = path.join(runDir, set);
    if (!fs.statSync(setDir).isDirectory()) continue;
    for (const page of fs.readdirSync(setDir).sort()) {
      const file = path.join(setDir, page, 'result.json');
      if (!fs.existsSync(file)) continue;
      const r = readResult(file);
      r.dir = `${set}/${page}`;
      r.vp = r.viewport && r.viewport.width ? `${r.viewport.width}x${r.viewport.height}` : r.viewport;
      if (viewport && r.vp !== viewport) continue;
      if (r.scale && r.scale !== 1) r.vp += ` @ ${r.scale}x`;
      if (r.error) failed.push(r);
      else results.push(r);
    }
  }
  return { results, failed };
}

function pagePixelTotal(pixels) {
  if (!pixels || !Array.isArray(pixels.a) || !Array.isArray(pixels.b)) return 0;
  const w = Math.max(pixels.a[0] || 0, pixels.b[0] || 0);
  const h = Math.max(pixels.a[1] || 0, pixels.b[1] || 0);
  return w * h;
}

function boxShare(result, key) {
  if (!result || !result.compared) return null;
  const count = (result[key] || {})[1] || 0;
  return count / result.compared;
}

const fmtPct = (v) => (v === null || v === undefined ? '-' : `${(v * 100).toFixed(2)}%`);

export function evaluatePage(result, config, baselineResult = null) {
  const key = result.dir || `${result.set || 'page'}/${result.page || 'unknown'}`;
  const limits = {
    requireTreeSame: config.requireTreeSame,
    requireSameDimensions: config.requireSameDimensions,
    requireCleanResources: config.requireCleanResources,
    ...config.page,
    ...config.pages?.[key],
  };
  const violations = [];

  if (result.error) {
    violations.push(`capture error: ${result.error}`);
    return { key, pass: false, metrics: null, violations, baselineDiff: null };
  }

  const pixels = result.pixels;
  const abs1 = boxShare(result, 'abs');
  const local1 = boxShare(result, 'local');
  const size1 = boxShare(result, 'size');
  const renderDiffers = result.render_differs || 0;
  const treeSame = Boolean(result.tree?.same);
  const metrics = {
    compared: result.compared || 0,
    treeSame,
    abs1pxShare: abs1,
    local1pxShare: local1,
    size1pxShare: size1,
    renderDiffers,
    pixelTolerance: pixels?.tolerance ?? null,
    differingPixels: pixels?.differing ?? null,
    pixelDiffShare: pixels?.share ?? null,
    pixelDiffCommonShare: pixels?.share_common_area ?? null,
    totalPixels: pagePixelTotal(pixels),
    dimensionsMatch: Boolean(pixels?.a && pixels?.b && pixels.a[0] === pixels.b[0] && pixels.a[1] === pixels.b[1]),
  };

  if (result.screenshot_error || !pixels || pixels.error || typeof pixels.share !== 'number' || typeof pixels.differing !== 'number') {
    violations.push(`incomplete image comparison (${result.screenshot_error || pixels?.error || 'missing pixdiff data'})`);
  } else {
    if (pixels.tolerance !== config.tolerance) {
      violations.push(`pixdiff tolerance ${pixels.tolerance} does not match configured tolerance ${config.tolerance}`);
    }
    if (limits.requireSameDimensions && !metrics.dimensionsMatch) {
      violations.push(`image dimensions differ: chromium ${pixels.a?.join('x')} vs krate-doc ${pixels.b?.join('x')}`);
    }
    if (limits.maxPixelDiffShare !== undefined && pixels.share > limits.maxPixelDiffShare) {
      violations.push(`pixel diff share ${fmtPct(pixels.share)} exceeds ${fmtPct(limits.maxPixelDiffShare)} (tolerance ${pixels.tolerance})`);
    }
    if (limits.maxPixelDiffCommonShare !== undefined && typeof pixels.share_common_area === 'number' && pixels.share_common_area > limits.maxPixelDiffCommonShare) {
      violations.push(`common-area pixel diff share ${fmtPct(pixels.share_common_area)} exceeds ${fmtPct(limits.maxPixelDiffCommonShare)}`);
    }
    if (limits.maxDifferingPixels !== undefined && pixels.differing > limits.maxDifferingPixels) {
      violations.push(`differing pixels ${pixels.differing} exceeds ${limits.maxDifferingPixels}`);
    }
  }

  if (result.png_truncated) {
    violations.push('native PNG was truncated');
  }
  if (limits.requireCleanResources) {
    const missing = result.krate_missing?.length || 0;
    const blocked = result.krate_blocked?.length || 0;
    const chromium = result.chromium_failed_requests;
    if (!Number.isSafeInteger(chromium) || chromium < 0) {
      violations.push('missing Chromium resource evidence, recapture the page');
    }
    if (missing || blocked || chromium > 0) {
      violations.push(`resource load failed (missing=${missing}, blocked=${blocked}, chromium=${chromium})`);
    }
  }
  if (limits.requireTreeSame && !treeSame) {
    violations.push('element tree differs from Chromium');
  }
  if (result.compared > 0) {
    if (limits.minAbs1pxShare !== undefined && abs1 < limits.minAbs1pxShare) {
      violations.push(`abs 1px box match ${fmtPct(abs1)} is below ${fmtPct(limits.minAbs1pxShare)}`);
    }
    if (limits.minLocal1pxShare !== undefined && local1 < limits.minLocal1pxShare) {
      violations.push(`local 1px box match ${fmtPct(local1)} is below ${fmtPct(limits.minLocal1pxShare)}`);
    }
    if (limits.minSize1pxShare !== undefined && size1 < limits.minSize1pxShare) {
      violations.push(`size 1px box match ${fmtPct(size1)} is below ${fmtPct(limits.minSize1pxShare)}`);
    }
  }
  if (limits.maxRenderDiffers !== undefined && renderDiffers > limits.maxRenderDiffers) {
    violations.push(`elements rendered by one engine only (${renderDiffers}) exceeds ${limits.maxRenderDiffers}`);
  }

  let baselineDiff = null;
  if (baselineResult && !baselineResult.error) {
    const bLimits = config.baseline || DEFAULT_BASELINE_LIMITS;
    const basePixels = baselineResult.pixels;
    const baseAbs1 = boxShare(baselineResult, 'abs');
    const baseLocal1 = boxShare(baselineResult, 'local');
    const baseTreeSame = Boolean(baselineResult.tree?.same);
    baselineDiff = {
      pixelShareDelta: pixels && basePixels && typeof pixels.share === 'number' && typeof basePixels.share === 'number'
        ? pixels.share - basePixels.share
        : null,
      differingPixelsDelta: pixels && basePixels && typeof pixels.differing === 'number' && typeof basePixels.differing === 'number'
        ? pixels.differing - basePixels.differing
        : null,
      abs1pxShareDelta: abs1 !== null && baseAbs1 !== null ? abs1 - baseAbs1 : null,
      local1pxShareDelta: local1 !== null && baseLocal1 !== null ? local1 - baseLocal1 : null,
      treeRegressed: baseTreeSame && !treeSame,
    };

    if (bLimits.forbidNewTreeMismatch && baselineDiff.treeRegressed) {
      violations.push('regression vs baseline: element tree previously matched Chromium and now differs');
    }
    if (baselineDiff.pixelShareDelta !== null && bLimits.maxPixelShareRegression !== undefined
      && baselineDiff.pixelShareDelta > bLimits.maxPixelShareRegression + 1e-12) {
      violations.push(`regression vs baseline: pixel diff share increased by +${fmtPct(baselineDiff.pixelShareDelta)} (limit +${fmtPct(bLimits.maxPixelShareRegression)})`);
    }
    if (baselineDiff.differingPixelsDelta !== null && bLimits.maxDifferingPixelsRegression !== undefined
      && baselineDiff.differingPixelsDelta > bLimits.maxDifferingPixelsRegression) {
      violations.push(`regression vs baseline: differing pixels increased by +${baselineDiff.differingPixelsDelta} (limit +${bLimits.maxDifferingPixelsRegression})`);
    }
    if (baselineDiff.abs1pxShareDelta !== null && bLimits.maxBoxShareRegression !== undefined
      && -baselineDiff.abs1pxShareDelta > bLimits.maxBoxShareRegression + 1e-12) {
      violations.push(`regression vs baseline: abs 1px box match dropped by ${fmtPct(-baselineDiff.abs1pxShareDelta)} (limit ${fmtPct(bLimits.maxBoxShareRegression)})`);
    }
    if (baselineDiff.local1pxShareDelta !== null && bLimits.maxBoxShareRegression !== undefined
      && -baselineDiff.local1pxShareDelta > bLimits.maxBoxShareRegression + 1e-12) {
      violations.push(`regression vs baseline: local 1px box match dropped by ${fmtPct(-baselineDiff.local1pxShareDelta)} (limit ${fmtPct(bLimits.maxBoxShareRegression)})`);
    }
  }

  return { key, pass: violations.length === 0, metrics, violations, baselineDiff };
}

export function evaluateRun(results, failed, config, baselineResults = null) {
  validateThresholds(config);
  const violations = [];
  const baselineMap = new Map();
  if (baselineResults) {
    for (const r of baselineResults) {
      const key = r.dir || `${r.set || 'page'}/${r.page || 'unknown'}`;
      baselineMap.set(key, r);
    }
  }

  if (results.length === 0 && failed.length === 0) {
    violations.push('no pages evaluated');
  }

  const pages = [];
  const seen = new Set();
  for (const r of failed) {
    const ev = evaluatePage(r, config, baselineMap.get(r.dir));
    seen.add(ev.key);
    pages.push(ev);
  }
  for (const r of results) {
    const key = r.dir || `${r.set || 'page'}/${r.page || 'unknown'}`;
    const ev = evaluatePage(r, config, baselineMap.get(key));
    seen.add(ev.key);
    pages.push(ev);
  }

  if (baselineResults && (config.baseline?.forbidMissingPages ?? true)) {
    for (const key of baselineMap.keys()) {
      if (!seen.has(key)) {
        violations.push(`regression vs baseline: missing page ${key}`);
      }
    }
  }

  let totalCompared = 0;
  let totalAbs1 = 0;
  let totalLocal1 = 0;
  let totalSize1 = 0;
  let totalRenderDiffers = 0;
  let treeMismatches = 0;
  let totalPixels = 0;
  let totalDifferingPixels = 0;
  let pagesWithPixels = 0;
  for (const r of results) {
    totalCompared += r.compared || 0;
    totalAbs1 += (r.abs || {})[1] || 0;
    totalLocal1 += (r.local || {})[1] || 0;
    totalSize1 += (r.size || {})[1] || 0;
    totalRenderDiffers += r.render_differs || 0;
    if (!r.tree?.same) treeMismatches++;
    if (r.pixels && !r.pixels.error && typeof r.pixels.differing === 'number') {
      const n = pagePixelTotal(r.pixels);
      if (n > 0) {
        totalPixels += n;
        totalDifferingPixels += r.pixels.differing;
        pagesWithPixels++;
      }
    }
  }

  const aggPixelShare = totalPixels > 0 ? totalDifferingPixels / totalPixels : null;
  const aggAbs1 = totalCompared > 0 ? totalAbs1 / totalCompared : null;
  const aggLocal1 = totalCompared > 0 ? totalLocal1 / totalCompared : null;
  const aggSize1 = totalCompared > 0 ? totalSize1 / totalCompared : null;

  const agg = config.aggregate || {};
  if (agg.maxPixelDiffShare !== undefined && aggPixelShare !== null && aggPixelShare > agg.maxPixelDiffShare) {
    violations.push(`aggregate pixel diff share ${fmtPct(aggPixelShare)} exceeds ${fmtPct(agg.maxPixelDiffShare)}`);
  }
  if (agg.maxDifferingPixels !== undefined && pagesWithPixels > 0 && totalDifferingPixels > agg.maxDifferingPixels) {
    violations.push(`aggregate differing pixels ${totalDifferingPixels} exceeds ${agg.maxDifferingPixels}`);
  }
  if (agg.minAbs1pxShare !== undefined && aggAbs1 !== null && aggAbs1 < agg.minAbs1pxShare) {
    violations.push(`aggregate abs 1px box match ${fmtPct(aggAbs1)} is below ${fmtPct(agg.minAbs1pxShare)}`);
  }
  if (agg.minLocal1pxShare !== undefined && aggLocal1 !== null && aggLocal1 < agg.minLocal1pxShare) {
    violations.push(`aggregate local 1px box match ${fmtPct(aggLocal1)} is below ${fmtPct(agg.minLocal1pxShare)}`);
  }
  if (agg.minSize1pxShare !== undefined && aggSize1 !== null && aggSize1 < agg.minSize1pxShare) {
    violations.push(`aggregate size 1px box match ${fmtPct(aggSize1)} is below ${fmtPct(agg.minSize1pxShare)}`);
  }
  if (agg.maxTreeMismatches !== undefined && treeMismatches > agg.maxTreeMismatches) {
    violations.push(`tree mismatches ${treeMismatches} exceeds ${agg.maxTreeMismatches}`);
  }
  if (agg.maxRenderDiffers !== undefined && totalRenderDiffers > agg.maxRenderDiffers) {
    violations.push(`aggregate render-only-in-one-engine count ${totalRenderDiffers} exceeds ${agg.maxRenderDiffers}`);
  }

  const pageFailures = pages.filter((p) => !p.pass);
  const pass = violations.length === 0 && pageFailures.length === 0;
  return {
    schema: 1,
    pass,
    preset: config.name,
    tolerance: config.tolerance,
    baseline_compared: Boolean(baselineResults),
    summary: {
      pages_evaluated: pages.length,
      pages_passed: pages.length - pageFailures.length,
      pages_failed: pageFailures.length,
      failed_captures: failed.length,
      compared_elements: totalCompared,
      abs_1px_share: aggAbs1,
      local_1px_share: aggLocal1,
      size_1px_share: aggSize1,
      tree_mismatches: treeMismatches,
      render_differs: totalRenderDiffers,
      total_pixels: totalPixels,
      differing_pixels: totalDifferingPixels,
      pixel_diff_share: aggPixelShare,
    },
    thresholds: config,
    violations,
    page_failures: pageFailures.map(({ key, violations: v, metrics, baselineDiff }) => ({
      key,
      violations: v,
      metrics,
      baselineDiff,
    })),
    pages,
  };
}

export function formatMarkdown(evaluation) {
  const s = evaluation.summary;
  const agg = evaluation.thresholds.aggregate || {};
  const lines = [
    `### Visual regression thresholds (${evaluation.preset}, tolerance ${evaluation.tolerance}): ${evaluation.pass ? 'PASS' : 'FAIL'}`,
    '',
    `Pages: ${s.pages_passed}/${s.pages_evaluated} passed` + (evaluation.baseline_compared ? ' (with baseline regression check)' : '') + '.',
    '',
    '| Metric | Observed | Limit | Status |',
    '| --- | ---: | ---: | :---: |',
    `| Aggregate pixel diff (> ${evaluation.tolerance}) | ${fmtPct(s.pixel_diff_share)} (${s.differing_pixels} px) | ${agg.maxPixelDiffShare !== undefined ? `<= ${fmtPct(agg.maxPixelDiffShare)}` : '-'} | ${agg.maxPixelDiffShare === undefined || s.pixel_diff_share === null || s.pixel_diff_share <= agg.maxPixelDiffShare ? 'pass' : 'FAIL'} |`,
    `| Aggregate abs 1px boxes | ${fmtPct(s.abs_1px_share)} | ${agg.minAbs1pxShare !== undefined ? `>= ${fmtPct(agg.minAbs1pxShare)}` : '-'} | ${agg.minAbs1pxShare === undefined || s.abs_1px_share === null || s.abs_1px_share >= agg.minAbs1pxShare ? 'pass' : 'FAIL'} |`,
    `| Aggregate local 1px boxes | ${fmtPct(s.local_1px_share)} | ${agg.minLocal1pxShare !== undefined ? `>= ${fmtPct(agg.minLocal1pxShare)}` : '-'} | ${agg.minLocal1pxShare === undefined || s.local_1px_share === null || s.local_1px_share >= agg.minLocal1pxShare ? 'pass' : 'FAIL'} |`,
    `| Element tree mismatches | ${s.tree_mismatches} | ${agg.maxTreeMismatches !== undefined ? `<= ${agg.maxTreeMismatches}` : '-'} | ${agg.maxTreeMismatches === undefined || s.tree_mismatches <= agg.maxTreeMismatches ? 'pass' : 'FAIL'} |`,
    `| One-engine-only elements | ${s.render_differs} | ${agg.maxRenderDiffers !== undefined ? `<= ${agg.maxRenderDiffers}` : '-'} | ${agg.maxRenderDiffers === undefined || s.render_differs <= agg.maxRenderDiffers ? 'pass' : 'FAIL'} |`,
    '',
  ];
  if (evaluation.violations.length) {
    lines.push('Run-level violations:');
    for (const v of evaluation.violations) lines.push(`- ${v}`);
    lines.push('');
  }
  if (evaluation.page_failures.length) {
    lines.push('Failing pages:');
    for (const f of evaluation.page_failures.slice(0, 30)) {
      lines.push(`- \`${f.key}\`: ${f.violations.join('; ')}`);
    }
    if (evaluation.page_failures.length > 30) {
      lines.push(`- ... and ${evaluation.page_failures.length - 30} more`);
    }
    lines.push('');
  }
  return lines.join('\n');
}

export function extractThresholdOptions(args) {
  const overrides = {};
  if (args.tolerance !== undefined) overrides.tolerance = args.tolerance;
  if (args['max-pixel-share'] !== undefined) overrides.maxPixelDiffShare = args['max-pixel-share'];
  if (args['max-differing-pixels'] !== undefined) overrides.maxDifferingPixels = args['max-differing-pixels'];
  if (args['min-abs-1px'] !== undefined) overrides.minAbs1pxShare = args['min-abs-1px'];
  if (args['min-local-1px'] !== undefined) overrides.minLocal1pxShare = args['min-local-1px'];
  if (args['max-pixel-share-regression'] !== undefined) overrides.maxPixelShareRegression = args['max-pixel-share-regression'];
  if (args['max-differing-pixels-regression'] !== undefined) overrides.maxDifferingPixelsRegression = args['max-differing-pixels-regression'];
  const hasAny = Boolean(args.preset || args.thresholds || args.baseline || Object.keys(overrides).length);
  return {
    enabled: hasAny,
    preset: args.preset,
    file: args.thresholds,
    baseline: args.baseline,
    overrides,
  };
}

function parseCli(argv) {
  let runDir = null;
  const opts = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith('--')) {
      if (runDir) throw new Error(`unexpected argument: ${a}`);
      runDir = a;
      continue;
    }
    const key = a.slice(2);
    if (key === 'json') {
      opts.json = true;
    } else {
      const next = argv[++i];
      if (next === undefined || next.startsWith('--')) throw new Error(`missing value for --${key}`);
      opts[key] = next;
    }
  }
  return { runDir, opts };
}

function main() {
  let parsed;
  try {
    parsed = parseCli(process.argv.slice(2));
  } catch (e) {
    console.error(e.message);
    process.exit(2);
  }
  if (!parsed.runDir) {
    console.error('usage: thresholds.mjs <run-dir> [--preset site|strict-component|exact] [--thresholds file.json] [--baseline <dir>] [--viewport WxH] [--tolerance N] [--max-pixel-share F] [--max-differing-pixels N] [--min-abs-1px F] [--min-local-1px F] [--max-pixel-share-regression F] [--max-differing-pixels-regression N] [--out gate.json] [--json]');
    process.exit(2);
  }
  const { opts } = parsed;
  const spec = extractThresholdOptions(opts);
  const config = loadThresholds(spec);
  const { results, failed } = readRunDir(parsed.runDir, { viewport: opts.viewport || null });
  const baseline = opts.baseline ? readRunDir(opts.baseline, { viewport: opts.viewport || null }).results : null;
  const evaluation = evaluateRun(results, failed, config, baseline);
  if (opts.out) {
    fs.writeFileSync(opts.out, JSON.stringify(evaluation, null, 2) + '\n');
  }
  if (opts.json) console.log(JSON.stringify(evaluation, null, 2));
  else console.log(formatMarkdown(evaluation));
  if (!evaluation.pass) process.exitCode = 1;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
