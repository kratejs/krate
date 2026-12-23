// Markdown from a run of run.mjs: totals per site, then every scenario and
// step with the first difference of the steps that failed.
//
//   node report.mjs <out dir>/results.json > report.md
import fs from 'node:fs';

const { seconds, results } = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const ran = results.filter((r) => !r.skipped);
const sites = [...new Set(ran.map((r) => r.site))];
const out = [];
out.push('| Site | Scenarios passed | Steps passed |', '| --- | --- | --- |');
for (const site of [...sites, null]) {
  const set = ran.filter((r) => site === null || r.site === site);
  const steps = set.flatMap((r) => r.steps);
  out.push(`| ${site ?? 'all'} | ${set.filter((r) => r.pass).length} of ${set.length} | ${steps.filter((s) => s.pass).length} of ${steps.length} |`);
}
out.push('', `Run time: ${seconds} s.`, '');
const cell = (s) => String(s).replace(/\|/g, '\\|').replace(/\n/g, ' ').slice(0, 160);
for (const r of ran) {
  const passed = r.steps.filter((s) => s.pass).length;
  out.push(`### ${r.pass ? 'pass' : 'FAIL'}: ${r.name} (${passed} of ${r.steps.length})`);
  if (r.pass && r.steps.length === 1) {
    out.push('');
    continue;
  }
  out.push('', `Static box agreement of the page: ${r.baseline ? (100 * r.baseline.ratio).toFixed(1) : '-'}% of ${r.baseline?.compared ?? 0} elements within 1px.`, '', '| Step | Result | Boxes within 1px | First difference |', '| --- | --- | --- | --- |');
  for (const s of r.steps) {
    const d = (s.diffs || [])[0];
    const first = d ? `${d.what}: Chromium \`${cell(d.chromium)}\`, native \`${cell(d.native)}\`` : '';
    const more = (s.diffs || []).length > 1 ? ` (also ${s.diffs.slice(1).map((x) => x.what).join(', ')})` : '';
    out.push(`| \`${cell(s.step)}\` | ${s.pass ? 'pass' : 'FAIL'} | ${s.boxes ? `${(100 * s.boxes.ratio).toFixed(1)}% of ${s.boxes.compared}` : '-'} | ${first}${more} |`);
  }
  out.push('');
}
console.log(out.join('\n'));
