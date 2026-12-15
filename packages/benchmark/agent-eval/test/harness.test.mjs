import assert from 'node:assert/strict';
import test from 'node:test';
import { parseClaude, parseCodex } from '../src/agents.mjs';
import { Checks } from '../src/grade.mjs';
import { applySeed, taskIds, tasks } from '../src/tasks.mjs';
import { makePng, median, scrubbedEnv, workDir } from '../src/util.mjs';
import fs from 'node:fs';

import path from 'node:path';

test('median handles odd, even and empty input', () => {
  assert.equal(median([3, 1, 2]), 2);
  assert.equal(median([4, 1, 3, 2]), 2.5);
  assert.equal(median([null, undefined]), null);
});

test('scrubbedEnv drops agent and session variables', () => {
  process.env.CLAUDE_FOO = '1';
  process.env.T3_BAR = '1';
  process.env.MCP_X = '1';
  process.env.ANTHROPIC_API_KEY = 'x';
  const env = scrubbedEnv({ KEEP: 'y' });
  for (const k of ['CLAUDE_FOO', 'T3_BAR', 'MCP_X', 'ANTHROPIC_API_KEY']) assert.equal(env[k], undefined);
  assert.equal(env.KEEP, 'y');
  assert.ok(env.PATH);
});

test('makePng writes a PNG signature and IEND', () => {
  const b = makePng(8, 8);
  assert.equal(b.subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
  assert.equal(b.subarray(-8, -4).toString(), 'IEND');
});

test('Checks reports failures with details', () => {
  const c = new Checks();
  c.ok('a', true);
  c.ok('b', false, 'because');
  const r = c.result();
  assert.equal(r.pass, false);
  assert.match(r.notes, /b: because/);
  assert.equal(new Checks().result().pass, false, 'no checks is not a pass');
});

test('Checks.try turns a throw into a failed check', async () => {
  const c = new Checks();
  await c.try('boom', () => { throw new Error('nope\nstack'); });
  await c.try('fine', () => true);
  const r = c.result();
  assert.equal(r.checks.length, 2);
  assert.equal(r.checks[0].detail, 'nope');
  assert.equal(r.checks[1].pass, true);
});

test('there are 30 uniquely named tasks with prompts and graders', () => {
  assert.equal(tasks.length, 30);
  assert.equal(new Set(taskIds).size, 30);
  for (const t of tasks) {
    assert.ok(t.prompt.length > 30, t.id);
    assert.equal(typeof t.grade, 'function', t.id);
    assert.ok(t.category, t.id);
  }
});

test('prompts never name framework APIs', () => {
  const banned = /\b(getServerSideProps|generateStaticParams|useRouter|next\/|krate|useState|createSignal|route\.ts|server action|app router|pages router|metadata)\b/i;
  for (const t of tasks) assert.ok(!banned.test(t.prompt), `${t.id}: ${t.prompt.match(banned)?.[0]}`);
});

test('seeded tasks write files for both frameworks', () => {
  for (const t of tasks.filter((x) => x.seed)) {
    for (const fw of ['krate', 'next']) {
      const dir = fs.mkdtempSync(path.join(workDir(), 'unit-'));
      try {
        applySeed(t, fw, dir);
        const files = fs.readdirSync(dir, { recursive: true });
        assert.ok(files.length > 0, `${t.id}/${fw} seeded nothing`);
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    }
  }
});

test('parseClaude counts tool calls, MCP use and build attempts', () => {
  const lines = [
    { type: 'system', subtype: 'init', model: 'claude-sonnet-5-5', mcp_servers: [{ name: 'krate', status: 'connected' }] },
    { type: 'assistant', message: { content: [{ type: 'tool_use', name: 'mcp__krate__get_project_metadata', input: {} }, { type: 'tool_use', name: 'Bash', input: { command: 'npm run build' } }] } },
    { type: 'assistant', message: { content: [{ type: 'tool_use', name: 'Bash', input: { command: 'npx --no krate build' } }, { type: 'tool_use', name: 'Edit', input: {} }] } },
    { type: 'result', subtype: 'success', num_turns: 4, total_cost_usd: 0.5, result: 'done', usage: { input_tokens: 10, cache_read_input_tokens: 90, output_tokens: 5 } },
  ].map((x) => JSON.stringify(x)).join('\n');
  const r = parseClaude(lines);
  assert.equal(r.toolCalls, 4);
  assert.equal(r.mcpCalls, 1);
  assert.equal(r.buildAttempts, 2);
  assert.equal(r.turns, 4);
  assert.equal(r.tokens.input, 100);
  assert.equal(r.model, 'claude-sonnet-5-5');
});

test('parseCodex sums usage and counts commands and MCP calls', () => {
  const lines = [
    { type: 'item.completed', item: { type: 'command_execution', command: '/bin/bash -lc "next build"' } },
    { type: 'item.completed', item: { type: 'mcp_tool_call', server: 'krate', tool: 'explain_page' } },
    { type: 'item.completed', item: { type: 'agent_message', text: 'ok' } },
    { type: 'turn.completed', usage: { input_tokens: 100, cached_input_tokens: 60, output_tokens: 5, reasoning_output_tokens: 3 } },
  ].map((x) => JSON.stringify(x)).join('\n');
  const r = parseCodex(lines);
  assert.equal(r.toolCalls, 2);
  assert.equal(r.mcpCalls, 1);
  assert.equal(r.buildAttempts, 1);
  assert.equal(r.tokens.output, 8);
  assert.equal(r.terminal, 'completed');
});
