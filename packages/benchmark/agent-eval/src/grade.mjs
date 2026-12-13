// Deterministic grading: build the app, serve the production output, then run
// the task's behaviour checks with HTTP and Playwright. The same check code runs
// for both frameworks; it never reads source files.
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { freePort, killGroup, repoRoot, run, scrubbedEnv, sleep } from './util.mjs';

const require = createRequire(path.join(repoRoot, 'packages/benchmark/package.json'));

export class Checks {
  constructor() {
    this.items = [];
  }

  ok(name, cond, detail = '') {
    this.items.push({ name, pass: !!cond, detail: cond ? '' : String(detail).slice(0, 300) });
    return !!cond;
  }

  // Run an async assertion; a throw (timeout, missing element) is a failed check.
  async try(name, fn) {
    try {
      const v = await fn();
      this.items.push({ name, pass: v !== false, detail: '' });
    } catch (e) {
      this.items.push({ name, pass: false, detail: String(e.message || e).split('\n')[0].slice(0, 300) });
    }
  }

  result() {
    const failed = this.items.filter((i) => !i.pass);
    return { pass: failed.length === 0 && this.items.length > 0, checks: this.items, notes: failed.map((i) => (i.detail ? `${i.name}: ${i.detail}` : i.name)).join('; ') };
  }
}

export function buildCommand(fw, appDir) {
  const bin = (n) => path.join(appDir, 'node_modules/.bin', n);
  return fw === 'krate' ? [bin('krate'), ['build']] : [bin('next'), ['build']];
}

export function serveCommand(fw, appDir, port) {
  const bin = (n) => path.join(appDir, 'node_modules/.bin', n);
  return fw === 'krate' ? [bin('krate'), ['start', '--port', String(port), '--host', '127.0.0.1']] : [bin('next'), ['start', '-p', String(port), '-H', '127.0.0.1']];
}

export async function buildApp(fw, appDir, env = {}) {
  for (const d of ['dist', '.next', '.krate']) fs.rmSync(path.join(appDir, d), { recursive: true, force: true });
  const [cmd, args] = buildCommand(fw, appDir);
  const t0 = Date.now();
  const r = await run(cmd, args, { cwd: appDir, env: scrubbedEnv({ NEXT_TELEMETRY_DISABLED: '1', CI: '1', ...env }), timeoutMs: 300000 });
  const log = `${r.stdout}\n${r.stderr}`;
  return { ok: r.ok, ms: Date.now() - t0, log, warnings: [...new Set(log.match(/\bKR\d{4}\b/g) || [])] };
}

export async function startServer(fw, appDir, env = {}) {
  const port = await freePort();
  const [cmd, args] = serveCommand(fw, appDir, port);
  const child = spawn(cmd, args, { cwd: appDir, env: scrubbedEnv({ NEXT_TELEMETRY_DISABLED: '1', ...env }), stdio: ['ignore', 'pipe', 'pipe'], detached: true });
  let log = '';
  child.stdout.on('data', (d) => { log += d; });
  child.stderr.on('data', (d) => { log += d; });
  let exited = false;
  child.on('close', () => { exited = true; });
  const base = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 120 && !exited; i++) {
    try {
      await fetch(base + '/', { redirect: 'manual', signal: AbortSignal.timeout(2000) });
      return { base, port, log: () => log, stop: () => killGroup(child.pid) };
    } catch {
      await sleep(250);
    }
  }
  killGroup(child.pid);
  throw new Error(`server did not start: ${log.slice(-500)}`);
}

export async function launchBrowser() {
  const { chromium } = require('playwright');
  return chromium.launch({ headless: true });
}

// What a task grader sees.
export class Ctx {
  constructor({ fw, appDir, browser, server }) {
    this.fw = fw;
    this.appDir = appDir;
    this.browser = browser;
    this.server = server;
    this.checks = new Checks();
  }

  get base() {
    return this.server.base;
  }

  async get(p, opts = {}) {
    // Follows redirects unless the grader asks for redirect: 'manual'.
    return this.#fetch(p, { method: 'GET', redirect: 'follow', ...opts });
  }

  async post(p, body, opts = {}) {
    const isStr = typeof body === 'string';
    return this.#fetch(p, { method: 'POST', redirect: 'manual', headers: { 'content-type': isStr ? 'text/plain' : 'application/json', ...opts.headers }, body: isStr ? body : JSON.stringify(body) });
  }

  async #fetch(p, init) {
    const res = await fetch(this.base + p, { ...init, signal: AbortSignal.timeout(15000) });
    const text = await res.text();
    let json = null;
    try { json = JSON.parse(text); } catch { /* not JSON */ }
    return { status: res.status, headers: res.headers, text, json, type: res.headers.get('content-type') || '', location: res.headers.get('location') || '' };
  }

  // Open a page, wait for the network to settle so hydration has run, and hand
  // it to fn. The browser context is closed afterwards.
  async page(p, fn, { settle = true, viewport, pre } = {}) {
    const context = await this.browser.newContext({ viewport: viewport || { width: 1100, height: 800 } });
    const page = await context.newPage();
    page.setDefaultTimeout(6000);
    if (pre) pre(page);
    try {
      await page.goto(this.base + p, { waitUntil: settle ? 'networkidle' : 'commit', timeout: 20000 });
      return await fn(page);
    } finally {
      await context.close();
    }
  }

  // Rebuild (optionally after changing files or env) and restart the server.
  async restart({ env = {}, mutate } = {}) {
    this.server.stop();
    await sleep(300);
    if (mutate) mutate(this.appDir);
    const b = await buildApp(this.fw, this.appDir, env);
    if (!b.ok) throw new Error(`rebuild failed: ${b.log.slice(-400)}`);
    this.server = await startServer(this.fw, this.appDir, env);
  }
}

// Build, serve and grade one finished app. Never throws.
export async function gradeApp({ fw, appDir, task, browser }) {
  const out = { pass: false, notes: '', checks: [], build: null, warnings: [] };
  let ctx = null;
  try {
    const b = await buildApp(fw, appDir);
    out.build = { ok: b.ok, ms: b.ms, tail: b.log.slice(-1500) };
    out.warnings = b.warnings;
    if (!b.ok) {
      out.notes = 'build failed';
      return out;
    }
    const server = await startServer(fw, appDir);
    ctx = new Ctx({ fw, appDir, browser, server });
    await task.grade(ctx);
    const r = ctx.checks.result();
    Object.assign(out, r);
  } catch (e) {
    out.notes = `grader error: ${String(e.message || e).split('\n')[0]}`;
    if (ctx) {
      const r = ctx.checks.result();
      out.checks = r.checks;
      out.notes = `${out.notes}; ${r.notes}`;
    }
  } finally {
    if (ctx) ctx.server.stop();
  }
  return out;
}
