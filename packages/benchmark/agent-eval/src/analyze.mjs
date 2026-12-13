// Summarises a results directory into the compact JSON the docs page is built
// from (packages/web/src/data/agent-eval.json).
//
//   node src/analyze.mjs [--results <dir>] [--out <file>] [--print]
import fs from 'node:fs';
import path from 'node:path';
import { versions } from './fixtures.mjs';
import { parseArgs } from './run.mjs';
import { tasks } from './tasks.mjs';
import { evalRoot, median, repoRoot, workDir } from './util.mjs';

export const SETUP = {
  krate: 'The scaffold from this checkout\'s create-krate-app (react template): AGENTS.md, CLAUDE.md that imports it, and a project MCP server config (krate mcp --allow-tasks typecheck) for Claude Code (.mcp.json) and for Codex (.codex/config.toml, written by krate mcp install --client codex). The compiler binary is a source build of this commit; @krate/* packages are linked from this checkout.',
  next: 'The app create-next-app 16.5.1 generates: its AGENTS.md (points to the docs bundled in node_modules/next/dist/docs) and CLAUDE.md importing it, plus next-devtools-mcp 0.4.2 installed locally and configured as an MCP server for Claude Code (.mcp.json) and Codex (.codex/config.toml). create-next-app defaults otherwise (Cache Components and partial prefetching enabled in next.config.ts).',
};

export function load(dir) {
  return fs.readdirSync(dir).filter((f) => f.endsWith('.json')).map((f) => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8')));
}

export function summarize(results) {
  const rows = [];
  for (const agent of ['claude', 'codex']) {
    for (const fw of ['krate', 'next']) {
      const rs = results.filter((r) => r.agent === agent && r.fw === fw);
      if (!rs.length) continue;
      const passes = rs.filter((r) => r.pass).length;
      const tok = (r) => (r.tokens ? r.tokens.input + r.tokens.output : null);
      rows.push({
        agent, fw, runs: rs.length, passes,
        passRate: +(passes / rs.length).toFixed(3),
        medianSec: median(rs.map((r) => r.wallSec)),
        medianToolCalls: median(rs.map((r) => r.toolCalls)),
        medianTurns: agent === 'claude' ? median(rs.map((r) => r.turns)) : null,
        medianBuildAttempts: median(rs.map((r) => r.buildAttempts)),
        medianTokens: median(rs.map(tok)),
        medianCostUsd: agent === 'claude' ? median(rs.map((r) => r.costUsd)) : null,
        totalCostUsd: agent === 'claude' ? +rs.reduce((s, r) => s + (r.costUsd || 0), 0).toFixed(2) : null,
        runsUsingMcp: rs.filter((r) => r.mcpCalls > 0).length,
        medianMcpCalls: median(rs.map((r) => r.mcpCalls)),
        timeouts: rs.filter((r) => r.timedOut).length,
        buildFailures: rs.filter((r) => !r.buildOk).length,
      });
    }
  }
  return rows;
}

export function matrix(results) {
  return tasks.map((t) => {
    const cell = {};
    for (const r of results.filter((x) => x.task === t.id)) cell[`${r.agent}/${r.fw}`] = r.pass;
    return { id: t.id, category: t.category, prompt: t.prompt, results: cell };
  });
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const dir = path.resolve(args.results || path.join(workDir(), 'results'));
  const results = load(dir);
  const v = versions();
  const models = {};
  for (const a of ['claude', 'codex']) models[a] = [...new Set(results.filter((r) => r.agent === a).map((r) => r.model).filter(Boolean))];
  const out = {
    meta: {
      date: new Date().toISOString().slice(0, 10),
      gitSha: v.gitSha,
      versions: { krate: v.krate, next: v.next, react: v.react, nextDevtoolsMcp: v.nextDevtoolsMcp, claudeCode: v.claude, codex: v.codex, node: v.node },
      models,
      tasks: tasks.length,
      runs: results.length,
      attemptsPerTask: 1,
      timeoutMinutes: 10,
      setup: SETUP,
      machine: 'one shared Linux x64 machine, runs strictly sequential',
    },
    summary: summarize(results),
    tasks: matrix(results),
    analysis: JSON.parse(fs.readFileSync(path.join(evalRoot, 'analysis.json'), 'utf8')),
  };
  const text = JSON.stringify(out, null, 2) + '\n';
  if (args.print) process.stdout.write(text);
  else fs.writeFileSync(path.resolve(args.out || path.join(repoRoot, 'packages/web/src/data/agent-eval.json')), text);
}

if (import.meta.url === `file://${process.argv[1]}`) main();
