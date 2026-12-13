// Runs one agent (Claude Code or Codex) on one prepared app dir, and turns its
// transcript into metrics. Both run with a scrubbed environment and a private
// config dir so nothing from the user's own setup (CLAUDE.md, skills, hooks,
// MCP servers, plugins) reaches the run.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { run, scrubbedEnv, workDir } from './util.mjs';

export const WRAPPER = (task) => `You are working in this project directory. Task: ${task} When you are done, make sure the app builds.`;

const BUILD_RE = /\b(next|krate)\s+build\b|\b(npm|pnpm|yarn|bun)\s+(run\s+)?build\b|\bnpx\s+(--no\s+|--yes\s+|-y\s+)?(next|krate)\s+build\b/;
const countBuilds = (cmds) => cmds.filter((c) => BUILD_RE.test(c)).length;

// OAuth credentials: the child gets its own copy (the CLI replaces the file when
// it refreshes a token). Keep whichever copy is newer in both places, so a
// refresh inside a run does not leave the user's own login with a stale token.
export function syncClaudeCredentials(home) {
  const real = path.join(os.homedir(), '.claude', '.credentials.json');
  const mine = path.join(home, '.credentials.json');
  const exp = (p) => { try { const j = JSON.parse(fs.readFileSync(p, 'utf8')); return (j.claudeAiOauth || j).expiresAt || 0; } catch { return -1; } };
  const copy = (from, to) => { const tmp = `${to}.tmp.${process.pid}`; fs.copyFileSync(from, tmp); fs.chmodSync(tmp, 0o600); fs.renameSync(tmp, to); };
  fs.mkdirSync(home, { recursive: true });
  const a = exp(real);
  const b = exp(mine);
  if (a > b) copy(real, mine);
  else if (b > a) copy(mine, real);
}

export function claudeHome() {
  const home = path.join(workDir(), 'claude-home');
  syncClaudeCredentials(home);
  return home;
}

export async function runClaude({ appDir, prompt, mcpConfig, timeoutMs, transcript }) {
  const home = claudeHome();
  const args = [
    '-p', prompt,
    '--model', 'sonnet',
    '--output-format', 'stream-json', '--verbose',
    '--no-session-persistence',
    '--permission-mode', 'bypassPermissions',
    '--max-budget-usd', '8',
    '--disable-slash-commands',
    '--strict-mcp-config',
  ];
  if (mcpConfig) args.push('--mcp-config', mcpConfig);
  const t0 = Date.now();
  const r = await run('claude', args, { cwd: appDir, env: scrubbedEnv({ CLAUDE_CONFIG_DIR: home }), timeoutMs });
  syncClaudeCredentials(home);
  fs.writeFileSync(transcript, r.stdout);
  fs.writeFileSync(`${transcript}.stderr`, r.stderr);
  return { ...parseClaude(r.stdout), wallMs: Date.now() - t0, timedOut: r.timedOut, exitCode: r.code, stderr: r.stderr.slice(-2000) };
}

export function parseClaude(stdout) {
  const calls = [];
  const bashCmds = [];
  let final = null;
  let init = null;
  for (const line of String(stdout).split('\n')) {
    let m;
    try { m = JSON.parse(line); } catch { continue; }
    if (m.type === 'system' && m.subtype === 'init') init = m;
    if (m.type === 'assistant') {
      for (const c of m.message?.content || []) {
        if (c.type !== 'tool_use') continue;
        calls.push(c.name);
        if (c.name === 'Bash' && c.input?.command) bashCmds.push(String(c.input.command));
      }
    }
    if (m.type === 'result') final = m;
  }
  const usage = final?.usage || {};
  const mcpCalls = calls.filter((n) => n.startsWith('mcp__'));
  return {
    agent: 'claude',
    model: init?.model || Object.keys(final?.modelUsage || {})[0] || null,
    mcpServers: (init?.mcp_servers || []).map((s) => `${s.name}:${s.status}`),
    toolCalls: calls.length,
    turns: final?.num_turns ?? null,
    mcpCalls: mcpCalls.length,
    mcpTools: [...new Set(mcpCalls)],
    buildAttempts: countBuilds(bashCmds),
    costUsd: final?.total_cost_usd ?? null,
    tokens: { input: (usage.input_tokens || 0) + (usage.cache_creation_input_tokens || 0) + (usage.cache_read_input_tokens || 0), cachedInput: usage.cache_read_input_tokens || 0, output: usage.output_tokens || 0 },
    terminal: final?.subtype || final?.terminal_reason || (final ? 'result' : 'no-result'),
    finalMessage: String(final?.result || '').slice(-1500),
  };
}

export async function runCodex({ appDir, prompt, runDir, timeoutMs, transcript }) {
  const home = path.join(runDir, 'codex-home');
  fs.mkdirSync(home, { recursive: true });
  const auth = path.join(os.homedir(), '.codex', 'auth.json');
  fs.rmSync(path.join(home, 'auth.json'), { force: true });
  fs.symlinkSync(auth, path.join(home, 'auth.json'));
  fs.writeFileSync(path.join(home, 'config.toml'), 'approval_policy = "never"\nsandbox_mode = "workspace-write"\n\n[sandbox_workspace_write]\nnetwork_access = true\n');
  const args = ['exec', '--json', '--skip-git-repo-check', '--trust', '-s', 'workspace-write', '-C', appDir, prompt];
  const t0 = Date.now();
  const r = await run('codex', args, { cwd: appDir, env: scrubbedEnv({ CODEX_HOME: home }), timeoutMs });
  fs.writeFileSync(transcript, r.stdout);
  fs.writeFileSync(`${transcript}.stderr`, r.stderr);
  const model = codexModel(home);
  const sessions = path.join(home, 'sessions');
  if (fs.existsSync(sessions)) fs.cpSync(sessions, path.join(path.dirname(transcript), `${path.basename(transcript, '.jsonl')}.codex-sessions`), { recursive: true });
  return { ...parseCodex(r.stdout), model, wallMs: Date.now() - t0, timedOut: r.timedOut, exitCode: r.code, stderr: r.stderr.slice(-2000) };
}

function codexModel(home) {
  const walk = (d) => fs.existsSync(d) ? fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)])) : [];
  for (const f of walk(path.join(home, 'sessions'))) {
    const m = /"model":"([^"]+)"/.exec(fs.readFileSync(f, 'utf8'));
    if (m) return m[1];
  }
  return null;
}

export function parseCodex(stdout) {
  let tool = 0;
  let mcp = 0;
  const mcpTools = new Set();
  const cmds = [];
  const tokens = { input: 0, cachedInput: 0, output: 0 };
  let last = '';
  let turns = 0;
  let completed = false;
  for (const line of String(stdout).split('\n')) {
    let m;
    try { m = JSON.parse(line); } catch { continue; }
    if (m.type === 'turn.completed') {
      completed = true;
      turns++;
      tokens.input += m.usage?.input_tokens || 0;
      tokens.cachedInput += m.usage?.cached_input_tokens || 0;
      tokens.output += (m.usage?.output_tokens || 0) + (m.usage?.reasoning_output_tokens || 0);
    }
    if (m.type !== 'item.completed') continue;
    const it = m.item || {};
    if (it.type === 'agent_message') last = it.text || last;
    else if (it.type === 'command_execution') { tool++; cmds.push(String(it.command || '')); }
    else if (/mcp/i.test(it.type || '')) { tool++; mcp++; mcpTools.add(`${it.server || ''}.${it.tool || ''}`); }
    else if (['file_change', 'web_search', 'patch_apply'].includes(it.type)) tool++;
  }
  return {
    agent: 'codex',
    toolCalls: tool,
    turns: tool,
    mcpCalls: mcp,
    mcpTools: [...mcpTools],
    buildAttempts: countBuilds(cmds),
    costUsd: null,
    tokens,
    terminal: completed ? 'completed' : 'no-result',
    finalMessage: last.slice(-1500),
  };
}
