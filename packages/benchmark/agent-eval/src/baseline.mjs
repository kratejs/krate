// Grader sanity check without an agent: grade each task's untouched, seeded app.
// Every task must FAIL here (the task is not already done) and the app must
// build (otherwise a seeded fixture is broken).
//
//   node src/baseline.mjs [--tasks a,b] [--fws krate,next]
import fs from 'node:fs';
import path from 'node:path';
import { gradeApp, launchBrowser } from './grade.mjs';
import { parseArgs, prepareRun } from './run.mjs';
import { tasks } from './tasks.mjs';
import { workDir } from './util.mjs';

const args = parseArgs(process.argv.slice(2));
const only = args.tasks ? args.tasks.split(',') : null;
const fws = (args.fws || 'krate,next').split(',');
const browser = await launchBrowser();
let bad = 0;
for (const task of tasks.filter((t) => !only || only.includes(t.id))) {
  for (const fw of fws) {
    const app = prepareRun(task, fw, path.join(workDir(), 'runs', `baseline__${task.id}__${fw}`));
    const g = await gradeApp({ fw, appDir: app, task, browser });
    fs.rmSync(path.dirname(app), { recursive: true, force: true });
    const verdict = g.build && !g.build.ok ? 'BUILD-BROKEN' : g.pass ? 'UNEXPECTED-PASS' : 'ok (fails as expected)';
    if (verdict !== 'ok (fails as expected)') bad++;
    process.stdout.write(`${verdict.padEnd(24)} ${task.id} ${fw} ${g.build?.ok ? '' : (g.build?.tail || '').slice(-300)}\n`);
  }
}
await browser.close();
process.exit(bad ? 1 : 0);
