// Aggregates the result.json files of a run into Markdown and summary.json.
//
//   node report.mjs <run dir> [--viewport 1280x800] [--preset site|strict-component|exact]
//     [--thresholds file.json] [--baseline <dir>] [--enforce] > report.md
import fs from 'node:fs';
import path from 'node:path';
import { PROPS } from './props.mjs';
import { evaluateRun, extractThresholdOptions, formatMarkdown, loadThresholds, readRunDir } from './thresholds.mjs';

const args = process.argv.slice(2);
const runDir = args[0];
const flagValue = (name) => {
  const i = args.indexOf(name);
  return i !== -1 ? args[i + 1] : undefined;
};
const onlyViewport = flagValue('--viewport') || null;
const enforce = args.includes('--enforce');
if (!runDir || runDir.startsWith('--')) {
  console.error('usage: report.mjs <run dir> [--viewport WxH] [--preset site|strict-component|exact] [--thresholds file.json] [--baseline <dir>] [--enforce]');
  process.exit(2);
}

const thresholdSpec = extractThresholdOptions({
  preset: flagValue('--preset'),
  thresholds: flagValue('--thresholds'),
  baseline: flagValue('--baseline'),
  tolerance: flagValue('--tolerance'),
  'max-pixel-share': flagValue('--max-pixel-share'),
  'max-differing-pixels': flagValue('--max-differing-pixels'),
  'min-abs-1px': flagValue('--min-abs-1px'),
  'min-local-1px': flagValue('--min-local-1px'),
  'max-pixel-share-regression': flagValue('--max-pixel-share-regression'),
  'max-differing-pixels-regression': flagValue('--max-differing-pixels-regression'),
});
const thresholdConfig = thresholdSpec.enabled ? loadThresholds(thresholdSpec) : null;

const { results, failed } = readRunDir(runDir, { viewport: onlyViewport });

const pct = (n, d) => (d ? ((100 * n) / d).toFixed(1) : '-');
const median = (xs) => {
  const s = xs.filter((x) => x !== null && x !== undefined && !Number.isNaN(x)).sort((a, b) => a - b);
  return s.length ? (s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2) : NaN;
};
const max = (xs) => Math.max(...xs.filter((x) => x !== null && x !== undefined));
const f1 = (x) => (Number.isFinite(x) ? x.toFixed(1) : '-');

function totals(list) {
  const t = { pages: list.length, elements: 0, compared: 0, abs: { 1: 0, 3: 0, 10: 0 }, rel_pos: { 1: 0, 3: 0, 10: 0 }, size: { 1: 0, 3: 0, 10: 0 }, local: { 1: 0, 3: 0, 10: 0 }, render_differs: 0, excluded: { not_rendered: 0, display_contents: 0, inside_svg: 0, empty_inline: 0 }, mismatch_1px: {}, causes: {}, tree_differs: 0, prop_compared: 0 };
  for (const r of list) {
    t.elements += r.elements.chromium;
    t.compared += r.compared;
    t.render_differs += r.render_differs;
    t.prop_compared += r.prop_compared;
    if (!r.tree.same) t.tree_differs++;
    for (const k of ['abs', 'rel_pos', 'size', 'local']) for (const tol of [1, 3, 10]) t[k][tol] += (r[k] || {})[tol] || 0;
    for (const k of Object.keys(r.excluded)) t.excluded[k] = (t.excluded[k] || 0) + r.excluded[k];
    for (const k of Object.keys(r.mismatch_1px)) t.mismatch_1px[k] = (t.mismatch_1px[k] || 0) + r.mismatch_1px[k];
    for (const k of Object.keys(r.causes)) t.causes[k] = (t.causes[k] || 0) + r.causes[k];
  }
  return t;
}

const out = [];
const sets = [...new Set(results.map((r) => r.set))];
const T = totals(results);

out.push(`Pages: ${results.length} compared, ${failed.length} failed in krate-doc.`);
out.push('');
out.push('### Totals');
out.push('');
out.push('| Set | Pages | Elements | Compared | Abs 1px | Abs 3px | Abs 10px | Rel pos 1px | Rel pos 3px | Rel pos 10px | Size 1px | Size 3px | Size 10px | Pixel diff median |');
out.push('| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |');
const row = (name, list) => {
  const t = totals(list);
  const pix = median(list.map((r) => (r.pixels && r.pixels.share !== undefined ? r.pixels.share * 100 : null)));
  out.push(`| ${name} | ${t.pages} | ${t.elements} | ${t.compared} | ${pct(t.abs[1], t.compared)} | ${pct(t.abs[3], t.compared)} | ${pct(t.abs[10], t.compared)} | ${pct(t.rel_pos[1], t.compared)} | ${pct(t.rel_pos[3], t.compared)} | ${pct(t.rel_pos[10], t.compared)} | ${pct(t.size[1], t.compared)} | ${pct(t.size[3], t.compared)} | ${pct(t.size[10], t.compared)} | ${f1(pix)} |`);
};
for (const vp of [...new Set(results.map((r) => r.vp))]) {
  for (const s of sets) {
    const list = results.filter((r) => r.set === s && r.vp === vp);
    if (list.length) row(`${s} ${vp}`, list);
  }
  row(`**all ${vp}**`, results.filter((r) => r.vp === vp));
}
row('**all**', results);
out.push('');
out.push(`Percentages are shares of compared elements, summed over pages. Mean of the per-page shares: abs 1px ${f1(results.reduce((s, r) => s + (r.compared ? (100 * r.abs[1]) / r.compared : 0), 0) / results.length)}, abs 3px ${f1(results.reduce((s, r) => s + (r.compared ? (100 * r.abs[3]) / r.compared : 0), 0) / results.length)}, abs 10px ${f1(results.reduce((s, r) => s + (r.compared ? (100 * r.abs[10]) / r.compared : 0), 0) / results.length)}; median of the per-page abs 1px shares: ${f1(median(results.map((r) => (r.compared ? (100 * r.abs[1]) / r.compared : null))))}.`);
out.push('');
const share = (r, k, tol) => (r.compared ? (100 * ((r[k] || {})[tol] || 0)) / r.compared : null);
const mean = (xs) => {
  const v = xs.filter((x) => x !== null);
  return v.length ? v.reduce((a, b) => a + b, 0) / v.length : NaN;
};
const at95 = (k) => results.filter((r) => share(r, k, 1) !== null && share(r, k, 1) >= 95).length;
out.push(`Pages at 95 percent or more within 1px: absolute ${at95('abs')}, size and place in the parent ${at95('local')}, of ${results.length}.`);
out.push('');
out.push('### Without inherited offsets');
out.push('');
out.push('An element counts when its size and its position relative to the nearest ancestor with a box both agree, so an element that is only carried along by a wrong ancestor or an earlier wrong sibling is not counted again.');
out.push('');
out.push('| Set | Pages | Compared | Local 1px | Local 3px | Local 10px | Per-page mean 1px | Per-page median 1px | Pages at 95 or more |');
out.push('| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |');
const localRow = (name, list) => {
  const t = totals(list);
  const shares = list.map((r) => share(r, 'local', 1));
  out.push(`| ${name} | ${t.pages} | ${t.compared} | ${pct(t.local[1], t.compared)} | ${pct(t.local[3], t.compared)} | ${pct(t.local[10], t.compared)} | ${f1(mean(shares))} | ${f1(median(shares))} | ${shares.filter((x) => x !== null && x >= 95).length} |`);
};
for (const vp of [...new Set(results.map((r) => r.vp))]) {
  for (const s of sets) {
    const list = results.filter((r) => r.set === s && r.vp === vp);
    if (list.length) localRow(`${s} ${vp}`, list);
  }
  localRow(`**all ${vp}**`, results.filter((r) => r.vp === vp));
}
localRow('**all**', results);
out.push('');
out.push(`Excluded from the box comparison: ${T.excluded.not_rendered} not rendered in both engines, ${T.excluded.display_contents} display: contents in both, ${T.excluded.inside_svg} inside an inline svg, ${T.excluded.empty_inline} empty inline boxes. Rendered by one engine only (counted as mismatches): ${T.render_differs}. Pages whose element trees differ: ${T.tree_differs}.`);
out.push('');
out.push('### Mismatches over 1px, by kind');
out.push('');
const m = T.mismatch_1px;
out.push('| Kind | Elements | Share of mismatches |');
out.push('| --- | ---: | ---: |');
for (const [k, label] of [['inherited', 'right size, right place in its parent: only moved with an ancestor'], ['shifted', 'right size, moved inside its parent'], ['width', 'width differs'], ['height', 'height differs'], ['both', 'width and height differ'], ['render', 'rendered by one engine only']]) out.push(`| ${label} | ${m[k] || 0} | ${pct(m[k] || 0, m.total)} |`);
out.push(`| total | ${m.total} | |`);
out.push('');
out.push('### Where size mismatches start');
out.push('');
out.push('An element with a wrong size none of whose children has a wrong size.');
out.push('');
const c = T.causes;
out.push('| Kind | Elements | Share |');
out.push('| --- | ---: | ---: |');
for (const [k, label] of [['text_width', 'has text: width differs'], ['text_height', 'has text: height differs'], ['text_both', 'has text: both differ'], ['replaced', 'replaced element (img, svg, video, canvas, iframe)'], ['control', 'form control or details'], ['box', 'no text of its own'], ['render', 'rendered by one engine only']]) out.push(`| ${label} | ${c[k] || 0} | ${pct(c[k] || 0, c.total)} |`);
out.push(`| total | ${c.total} | |`);
out.push('');
out.push(`Elements with the right size that moved inside their parent: ${c.position}.`);
out.push('');

// Groups across pages.
const groups = new Map();
for (const r of results) {
  for (const g of r.groups) {
    let a = groups.get(g.key);
    if (!a) groups.set(g.key, (a = { key: g.key, kind: g.kind, count: 0, pages: 0, example: g.example, sum_dw: 0, sum_dh: 0, sum_dx: 0, sum_dy: 0 }));
    a.count += g.count;
    a.pages++;
    for (const k of ['sum_dw', 'sum_dh', 'sum_dx', 'sum_dy']) a[k] += g[k] || 0;
  }
}
const ranked = [...groups.values()].sort((a, b) => b.count - a.count);
out.push('### Mismatch groups');
out.push('');
out.push('Keyed by kind, tag and classes (per page only the 60 largest groups are kept).');
out.push('');
out.push('| Count | Pages | Group | Mean delta | Example |');
out.push('| ---: | ---: | --- | --- | --- |');
for (const g of ranked.slice(0, 50)) {
  const e = g.example;
  const delta = g.kind === 'position' ? `dx ${f1(g.sum_dx / g.count)} dy ${f1(g.sum_dy / g.count)}` : g.kind === 'render' ? '' : `dw ${f1(g.sum_dw / g.count)} dh ${f1(g.sum_dh / g.count)}`;
  out.push(`| ${g.count} | ${g.pages} | \`${g.key}\` | ${delta} | ${e.page} #${e.index}: chromium ${JSON.stringify(e.chromium)} krate-doc ${JSON.stringify(e.krate)} (${e.display.join(' / ')}) |`);
}
out.push('');

out.push('### Computed values that differ');
out.push('');
out.push(`Over ${T.prop_compared} elements rendered by both engines.`);
out.push('');
out.push('| Property | Differ | Share | Most common (Chromium vs krate-doc) |');
out.push('| --- | ---: | ---: | --- |');
for (const p of PROPS) {
  let differ = 0;
  const pairs = new Map();
  for (const r of results) {
    differ += r.props[p].differ;
    for (const x of r.props[p].pairs) {
      const key = `${x.chromium} | ${x.krate}`;
      const e = pairs.get(key);
      if (e) e.count += x.count;
      else pairs.set(key, { ...x });
    }
  }
  const top = [...pairs.values()].sort((a, b) => b.count - a.count).slice(0, 3);
  const clip = (s) => (s.length > 40 ? s.slice(0, 37) + '...' : s);
  out.push(`| ${p} | ${differ} | ${pct(differ, T.prop_compared)} | ${top.map((x) => `\`${clip(x.chromium)}\` vs \`${clip(x.krate)}\` x${x.count} (${x.element.slice(0, 30)})`).join('; ')} |`);
}
out.push('');

out.push('### Time and memory (krate-doc, one process per page)');
out.push('');
out.push('| | Parse and load | Style | Layout | Paint | Peak RSS MiB |');
out.push('| --- | ---: | ---: | ---: | ---: | ---: |');
const tm = (k) => results.map((r) => r.timing && r.timing[k]);
out.push(`| median | ${f1(median(tm('parse_ms')))} | ${f1(median(tm('style_ms')))} | ${f1(median(tm('layout_ms')))} | ${f1(median(tm('paint_ms')))} | ${f1(median(tm('peak_rss_kb')) / 1024)} |`);
out.push(`| worst | ${f1(max(tm('parse_ms')))} | ${f1(max(tm('style_ms')))} | ${f1(max(tm('layout_ms')))} | ${f1(max(tm('paint_ms')))} | ${f1(max(tm('peak_rss_kb')) / 1024)} |`);
out.push('');

out.push('### Per page');
out.push('');
out.push('| Page | Viewport | Elements | Compared | Abs 1 | Abs 3 | Abs 10 | Rel 1 | Size 1 | Pixels | Page height C / K | Tree | Parse | Style | Layout | Paint | RSS MiB |');
out.push('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- | ---: | ---: | ---: | ---: | ---: |');
for (const r of results) {
  const n = r.compared;
  const t = r.timing || {};
  out.push(`| ${r.set}: ${r.page} | ${r.vp} | ${r.elements.chromium} | ${n} | ${pct(r.abs[1], n)} | ${pct(r.abs[3], n)} | ${pct(r.abs[10], n)} | ${pct(r.rel_pos[1], n)} | ${pct(r.size[1], n)} | ${r.pixels && r.pixels.share !== undefined ? f1(r.pixels.share * 100) : '-'} | ${r.document.chromium.height} / ${r.document.krate.height} | ${r.tree.same ? 'same' : 'differs'} | ${f1(t.parse_ms)} | ${f1(t.style_ms)} | ${f1(t.layout_ms)} | ${f1(t.paint_ms)} | ${f1(t.peak_rss_kb / 1024)} |`);
}
out.push('');
out.push('### First mismatch per page');
out.push('');
out.push('The first element in document order where a mismatch starts. Pages without one match everywhere within 1px.');
out.push('');
const firsts = new Map();
for (const r of results) {
  if (!r.first) continue;
  let a = firsts.get(r.first.group);
  if (!a) firsts.set(r.first.group, (a = { group: r.first.group, pages: 0, elements: 0, example: r }));
  a.pages++;
  a.elements += r.compared - r.abs[1];
}
out.push(`Pages with no mismatch: ${results.filter((r) => !r.first).length} of ${results.length}.`);
out.push('');
out.push('| Pages | Elements off on those pages | First mismatch | Example |');
out.push('| ---: | ---: | --- | --- |');
for (const a of [...firsts.values()].sort((x, y) => y.pages - x.pages || y.elements - x.elements)) {
  const f = a.example.first;
  out.push(`| ${a.pages} | ${a.elements} | \`${a.group}\` | ${a.example.set}: ${f.page} #${f.index}: chromium ${JSON.stringify(f.chromium)} krate-doc ${JSON.stringify(f.krate)} |`);
}
out.push('');
out.push('| Page | Viewport | Index | Element | Kind | dw | dh | dx | dy | Chromium | krate-doc | Inside |');
out.push('| --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- |');
for (const r of results) {
  const f = r.first;
  if (!f) continue;
  out.push(`| ${r.set}: ${r.page} | ${r.vp} | ${f.index} | \`${f.element.slice(0, 48)}\` | ${f.kind} | ${f.dw} | ${f.dh} | ${f.dx} | ${f.dy} | ${JSON.stringify(f.chromium)} | ${JSON.stringify(f.krate)} | ${(f.inside || []).slice(0, 2).join(' < ')} |`);
}
out.push('');
if (failed.length) {
  out.push('### Failed in krate-doc');
  out.push('');
  for (const r of failed) out.push(`- ${r.set}: ${r.page} @${r.vp}: ${r.error}: ${(r.stderr || '').trim().split('\n').slice(-2).join(' / ').slice(0, 300)}`);
  out.push('');
}
const byAbs = results.filter((r) => r.compared >= 20).sort((a, b) => b.abs[1] / b.compared - a.abs[1] / a.compared);
out.push('### Best and worst pages (abs 1px, pages with at least 20 compared elements)');
out.push('');
for (const r of byAbs.slice(0, 5)) out.push(`- best: ${r.set}: ${r.page} @${r.vp}: ${pct(r.abs[1], r.compared)} (${r.compared} elements)`);
for (const r of byAbs.slice(-5)) out.push(`- worst: ${r.set}: ${r.page} @${r.vp}: ${pct(r.abs[1], r.compared)} (${r.compared} elements)`);
out.push('');
const treeBreaks = results.filter((r) => !r.tree.same);
if (treeBreaks.length) {
  out.push('### Pages whose element trees differ');
  out.push('');
  for (const r of treeBreaks) out.push(`- ${r.set}: ${r.page} @${r.vp}: chromium ${r.elements.chromium} elements, krate-doc ${r.elements.krate}; first difference: chromium #${r.tree.breaks[0]?.chromium_index} \`${r.tree.breaks[0]?.chromium}\` vs krate-doc \`${r.tree.breaks[0]?.krate}\``);
  out.push('');
}
let evaluation = null;
if (thresholdConfig) {
  const baseline = thresholdSpec.baseline ? readRunDir(thresholdSpec.baseline, { viewport: onlyViewport }).results : null;
  evaluation = evaluateRun(results, failed, thresholdConfig, baseline);
  out.push(formatMarkdown(evaluation));
}
console.log(out.join('\n'));
const summaryPayload = { totals: T, groups: ranked.slice(0, 200) };
if (evaluation) summaryPayload.thresholds = evaluation;
fs.writeFileSync(path.join(runDir, onlyViewport ? `summary-${onlyViewport}.json` : 'summary.json'), JSON.stringify(summaryPayload, null, 1));
if (enforce && evaluation && !evaluation.pass) process.exitCode = 1;
