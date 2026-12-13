// Re-grades finished runs without re-running any agent: the final app state of
// each run is still in <work>/runs/<id>/app. Use it after fixing a grader.
//
//   node src/regrade.mjs [--tasks a,b] [--fws ...] [--agents ...] [--results <dir>]
//
// The previous grade is kept in the record as `previous` when the verdict changes.
import fs from 'node:fs';
import path from 'node:path';
import { gradeApp, launchBrowser } from './grade.mjs';
import { parseArgs } from './run.mjs';
import { templatesDir } from './fixtures.mjs';
import { tasks } from './tasks.mjs';
import { sh, workDir } from './util.mjs';

const args = parseArgs(process.argv.slice(2));
const out = path.resolve(args.results || path.join(workDir(), 'results'));
const only = args.tasks ? args.tasks.split(',') : null;
const fws = args.fws ? args.fws.split(',') : null;
const agents = args.agents ? args.agents.split(',') : null;
const browser = await launchBrowser();
for (const f of fs.readdirSync(out).filter((x) => x.endsWith('.json')).sort()) {
  const rec = JSON.parse(fs.readFileSync(path.join(out, f), 'utf8'));
  if ((only && !only.includes(rec.task)) || (fws && !fws.includes(rec.fw)) || (agents && !agents.includes(rec.agent))) continue;
  const task = tasks.find((t) => t.id === rec.task);
  const app = path.join(workDir(), 'runs', rec.id, 'app');
  if (!task || !fs.existsSync(app)) continue;
  const restored = !fs.existsSync(path.join(app, 'node_modules'));
  if (restored) sh('cp', ['-a', path.join(templatesDir(), rec.fw, 'node_modules'), path.join(app, 'node_modules')]);
  const g = await gradeApp({ fw: rec.fw, appDir: app, task, browser });
  if (restored) fs.rmSync(path.join(app, 'node_modules'), { recursive: true, force: true });
  for (const d of ['.next', 'dist', '.krate']) fs.rmSync(path.join(app, d), { recursive: true, force: true });
  if (g.pass !== rec.pass) rec.previous = { pass: rec.pass, notes: rec.notes };
  Object.assign(rec, { pass: g.pass, notes: g.notes, checks: g.checks, buildOk: g.build?.ok ?? false, buildTail: g.pass ? '' : g.build?.tail || '', krateWarnings: g.warnings, regradedAt: new Date().toISOString() });
  fs.writeFileSync(path.join(out, f), JSON.stringify(rec, null, 1));
  process.stdout.write(`${rec.pass ? 'PASS' : 'FAIL'} ${rec.id}${rec.previous ? ` (was ${rec.previous.pass ? 'PASS' : 'FAIL'})` : ''} ${rec.pass ? '' : rec.notes.slice(0, 160)}\n`);
}
await browser.close();
