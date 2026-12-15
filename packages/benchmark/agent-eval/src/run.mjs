// Runs the eval, one run at a time, strictly sequentially.
//
//   node src/run.mjs [--tasks a,b] [--fws krate,next] [--agents claude,codex]
//                    [--timeout-min 10] [--force] [--results <dir>]
//
// Per run: copy the template, seed the task, run the agent, then grade the
// final state of the app (build, serve, behaviour checks). Results go to
// <work>/results/<task>__<fw>__<agent>.json and the transcripts to
// <work>/transcripts/.
import fs from 'node:fs';
import path from 'node:path';
import { runClaude, runCodex, WRAPPER } from './agents.mjs';
import { gradeApp, launchBrowser } from './grade.mjs';
import { applySeed, tasks } from './tasks.mjs';
import { templatesDir } from './fixtures.mjs';
import { sh, workDir } from './util.mjs';

export function parseArgs(argv) {
  const a = {};
  for (let i = 0; i < argv.length; i++) {
    if (!argv[i].startsWith('--')) continue;
    const k = argv[i].slice(2);
    const v = argv[i + 1] && !argv[i + 1].startsWith('--') ? argv[++i] : 'true';
    a[k] = v;
  }
  return a;
}

const git = (dir, ...args) => sh('git', args, { cwd: dir, env: { ...process.env, GIT_AUTHOR_NAME: 'eval', GIT_AUTHOR_EMAIL: 'eval@example.invalid', GIT_COMMITTER_NAME: 'eval', GIT_COMMITTER_EMAIL: 'eval@example.invalid' } });

export function prepareRun(task, fw, runDir) {
  fs.rmSync(runDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 });
  const app = path.join(runDir, 'app');
  fs.mkdirSync(runDir, { recursive: true });
  sh('cp', ['-a', path.join(templatesDir(), fw), app]);
  applySeed(task, fw, app);
  git(app, 'add', '-A');
  git(app, 'commit', '-q', '--allow-empty', '-m', 'seed');
  return app;
}

export async function runOne({ task, fw, agent, browser, timeoutMs, out }) {
  const id = `${task.id}__${fw}__${agent}`;
  const work = workDir();
  const runDir = path.join(work, 'runs', id);
  const tdir = path.join(work, 'transcripts');
  fs.mkdirSync(tdir, { recursive: true });
  const app = prepareRun(task, fw, runDir);
  const transcript = path.join(tdir, `${id}.jsonl`);
  const prompt = WRAPPER(task.prompt);
  const mcpJson = path.join(app, '.mcp.json');
  const a = agent === 'claude'
    ? await runClaude({ appDir: app, prompt, mcpConfig: fs.existsSync(mcpJson) ? mcpJson : null, timeoutMs, transcript })
    : await runCodex({ appDir: app, prompt, runDir, timeoutMs, transcript });
  const patch = git(app, 'diff', 'HEAD', '--', '.', ':!node_modules', ':!.next', ':!dist', ':!.krate').stdout;
  const untracked = git(app, 'ls-files', '--others', '--exclude-standard').stdout.trim().split('\n').filter(Boolean);
  fs.writeFileSync(path.join(tdir, `${id}.patch`), patch + (untracked.length ? `\n# untracked files:\n${untracked.join('\n')}\n` : ''));
  const g = await gradeApp({ fw, appDir: app, task, browser });
  const rec = {
    id, task: task.id, category: task.category, fw, agent,
    pass: g.pass, notes: g.notes, checks: g.checks, buildOk: g.build?.ok ?? false, buildTail: g.pass ? '' : g.build?.tail || '', krateWarnings: g.warnings,
    wallSec: Math.round(a.wallMs / 1000), timedOut: a.timedOut, exitCode: a.exitCode,
    model: a.model, toolCalls: a.toolCalls, turns: a.turns, mcpCalls: a.mcpCalls, mcpTools: a.mcpTools, mcpServers: a.mcpServers,
    buildAttempts: a.buildAttempts, costUsd: a.costUsd, tokens: a.tokens, terminal: a.terminal,
    finalMessage: a.finalMessage, agentStderr: a.stderr, changedFiles: untracked.length + (patch.match(/^diff --git/gm) || []).length,
    gradedAt: new Date().toISOString(),
  };
  fs.writeFileSync(path.join(out, `${id}.json`), JSON.stringify(rec, null, 1));
  // Keep node_modules only when the agent changed the dependencies, so the run
  // can be regraded later; otherwise regrade restores it from the template.
  const depsChanged = /^diff --git a\/(package\.json|package-lock\.json)/m.test(patch);
  for (const d of depsChanged ? ['.next', 'dist', '.krate'] : ['node_modules', '.next', 'dist', '.krate']) fs.rmSync(path.join(app, d), { recursive: true, force: true });
  process.stdout.write(`${rec.pass ? 'PASS' : 'FAIL'} ${id} ${rec.wallSec}s calls=${rec.toolCalls} mcp=${rec.mcpCalls} builds=${rec.buildAttempts}${rec.timedOut ? ' TIMEOUT' : ''} ${rec.pass ? '' : rec.notes.slice(0, 160)}\n`);
  return rec;
}

// Two harnesses at once would share run dirs and ports and corrupt the results.
function acquireLock() {
  const lock = path.join(workDir(), 'run.lock');
  try {
    const pid = Number(fs.readFileSync(lock, 'utf8'));
    if (pid && pid !== process.pid) {
      try { process.kill(pid, 0); throw new Error(`another harness is running (pid ${pid})`); } catch (e) { if (e.code !== 'ESRCH') throw e; }
    }
  } catch (e) { if (e.code !== 'ENOENT' && !/another harness/.test(e.message) && !(e instanceof SyntaxError)) throw e; if (/another harness/.test(e.message)) throw e; }
  fs.writeFileSync(lock, String(process.pid));
  process.on('exit', () => { try { fs.rmSync(lock); } catch { /* gone */ } });
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const only = args.tasks ? args.tasks.split(',') : null;
  const fws = (args.fws || 'krate,next').split(',');
  const agents = (args.agents || 'claude,codex').split(',');
  const timeoutMs = Number(args['timeout-min'] || 10) * 60000;
  const out = path.resolve(args.results || path.join(workDir(), 'results'));
  fs.mkdirSync(out, { recursive: true });
  acquireLock();
  const list = tasks.filter((t) => !only || only.includes(t.id));
  const jobs = [];
  for (const task of list) for (const fw of fws) for (const agent of agents) jobs.push({ task, fw, agent });
  process.stdout.write(`${jobs.length} runs, results in ${out}\n`);
  let browser = await launchBrowser();
  for (const j of jobs) {
    const f = path.join(out, `${j.task.id}__${j.fw}__${j.agent}.json`);
    if (fs.existsSync(f) && !args.force) continue;
    try {
      await runOne({ ...j, browser, timeoutMs, out });
    } catch (e) {
      process.stdout.write(`ERROR ${j.task.id} ${j.fw} ${j.agent}: ${e.stack || e}\n`);
      try { await browser.close(); } catch { /* closed */ }
      browser = await launchBrowser();
    }
  }
  await browser.close();
}

if (import.meta.url === `file://${process.argv[1]}`) await main();
