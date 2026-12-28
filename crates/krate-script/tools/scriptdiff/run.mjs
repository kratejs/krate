// Differential tests of page logic: the same page and the same steps in
// headless Chromium (scripts on) and in the native document with its script
// engine, compared after every step.
//
//   node run.mjs --bin <krate-headless> --examples <dist> --web <dist> --out <dir>
//       [--fonts fonts.txt] [--only substring] [--native-tasks <dist>]
//       [--engine native-logic --logic-lib <logic library> [--skip-independent-scripts]]
//
// With --engine native-logic, --bin is krate-logic-headless: the native
// document driven by the app's compiled logic library, with no script
// engine in the process. Only scenarios whose page is in the native tier
// of the site's _krate/native-logic.json run; the others are skipped. A
// page whose independent scripts (an analytics snippet) need the engine
// runs only with --skip-independent-scripts: its logic without them, which
// the result records.
//
// A scenario names a site, a page and steps (scenarios/*.mjs). After each
// step both engines let the same amount of virtual time pass, then report
// the serialized DOM, the state of form controls, the focus, the title, the
// location, console errors and the box of every element.
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { collect, launch, pagePath, parseArgs, serve } from '../../../krate-doc/tools/boxdiff/capture.mjs';
import { comparePage } from '../../../krate-doc/tools/boxdiff/compare.mjs';
import { PROPS } from '../../../krate-doc/tools/boxdiff/props.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const a = parseArgs(process.argv.slice(2));
if (!a.bin || !a.out) {
  console.error('usage: run.mjs --bin <krate-headless> --examples <dist> --web <dist> --out <dir> [--fonts fonts.txt] [--only substring]');
  process.exit(2);
}
const SITES = { examples: a.examples, web: a.web, 'native-tasks': a['native-tasks'], logic: a.logic, shadow: path.join(here, 'fixtures/shadow'), dates: path.join(here, 'fixtures/dates') };
const LOGIC = a.engine === 'native-logic';
if (LOGIC && !a['logic-lib']) {
  console.error('--engine native-logic needs --logic-lib <logic library>');
  process.exit(2);
}

// The route patterns of a site that are in the native tier.
const nativeRoutes = new Map();
function inNativeTier(root, page) {
  if (!nativeRoutes.has(root)) {
    let routes = [];
    try {
      const manifest = JSON.parse(fs.readFileSync(path.join(root, '_krate', 'native-logic.json'), 'utf8'));
      routes = manifest.routes.filter((r) => r.tier === 'native').map((r) => r.route);
    } catch {
      routes = [];
    }
    nativeRoutes.set(root, routes);
  }
  const route = '/' + page.replace(/(^|\/)index\.html$/, '').replace(/\/$/, '');
  return nativeRoutes.get(root).includes(route === '/' ? '/' : route.replace(/\/$/, ''));
}
const EPOCH = Date.UTC(2026, 0, 1, 12, 0, 0);
const SNAPSHOT = fs.readFileSync(path.join(here, 'snapshot.js'), 'utf8');
// --extra-init adds a script of the caller's to the one both engines run
// first (for tracing while debugging).
let DETERMINISTIC = path.join(here, 'deterministic.js');
if (a['extra-init']) {
  const joined = path.join(a.out, 'init.js');
  fs.mkdirSync(a.out, { recursive: true });
  fs.writeFileSync(joined, fs.readFileSync(DETERMINISTIC, 'utf8') + '\n' + fs.readFileSync(a['extra-init'], 'utf8'));
  DETERMINISTIC = joined;
}
const NATIVE_ORIGIN = 'https://app.localhost';
const STEP_LIMIT_MS = 60000;

// Time after a step, in slices: a request answered in one slice is seen by
// the timers of the next in both engines.
const SETTLE = { idle: [200, 200, 200, 200, 200], step: [100, 100, 100] };

class Native {
  constructor(root, page, viewport) {
    const args = ['--root', root, '--page', page, '--viewport', `${viewport.width}x${viewport.height}`, '--virtual-time', String(EPOCH), '--virtual-now', '1000'];
    if (LOGIC) args.push('--lib', a['logic-lib']);
    if (LOGIC && a['skip-independent-scripts']) args.push('--skip-independent-scripts');
    else args.push('--init', DETERMINISTIC);
    if (a.fonts) args.push('--fonts', a.fonts);
    this.proc = spawn(a.bin, args, { stdio: ['pipe', 'pipe', 'pipe'], env: { ...process.env, TZ: 'UTC' } });
    this.stderr = '';
    this.proc.stderr.on('data', (d) => (this.stderr += d));
    this.waiting = [];
    this.exited = false;
    readline.createInterface({ input: this.proc.stdout }).on('line', (line) => {
      const w = this.waiting.shift();
      if (w) w.resolve(line);
    });
    this.proc.on('exit', (code, signal) => {
      this.exited = true;
      for (const w of this.waiting.splice(0)) w.reject(new Error(`native engine exited (${signal || code}): ${this.stderr.slice(-400)}`));
    });
  }
  send(line) {
    if (this.exited) return Promise.reject(new Error(`native engine exited: ${this.stderr.slice(-400)}`));
    return new Promise((resolve, reject) => {
      this.waiting.push({ resolve, reject });
      this.proc.stdin.write(line.replace(/\n/g, ' ') + '\n');
    });
  }
  async ok(line) {
    const reply = await this.send(line);
    if (!reply.startsWith('ok')) throw new Error(`native: ${line.slice(0, 80)} -> ${reply.slice(0, 300)}`);
    return reply.slice(3);
  }
  // Evaluates source that may span lines.
  async eval(source) {
    return JSON.parse(await this.ok(`eval (0,eval)(${JSON.stringify(source)})`));
  }
  // What a step asks of the page. With a script engine everything is
  // evaluated in the page; the compiled tier has no engine, so its runner
  // answers the same questions natively.
  async point(selector) {
    if (LOGIC) return JSON.parse(await this.ok(`point ${selector}`));
    return this.eval(POINT(selector));
  }
  async snapshot() {
    if (LOGIC) return JSON.parse(await this.ok('snapshot'));
    return this.eval(SNAPSHOT);
  }
  async scrollTo(x, y) {
    if (LOGIC) return this.ok(`scrollto ${x} ${y}`);
    return this.eval(`window.scrollTo(${x}, ${y})`);
  }
  async history(direction) {
    if (LOGIC) return this.ok(direction);
    return this.eval(`history.${direction}()`);
  }
  // An `eval` step: the few expressions the scenarios use that have a
  // native answer; any other cannot run without an engine.
  async evalStep(source) {
    if (!LOGIC) return this.eval(source);
    if (/^void location\.reload\(\)$/.test(source)) {
      await this.ok('reload');
      return null;
    }
    if (source === 'Object.keys(localStorage).sort().map((key) => [key, localStorage.getItem(key)])') {
      return JSON.parse(await this.ok('storage')).sort((x, y) => (x[0] < y[0] ? -1 : x[0] > y[0] ? 1 : 0));
    }
    throw new Error(`no script engine: cannot evaluate ${source.slice(0, 80)}`);
  }
  close() {
    if (!this.exited) {
      this.proc.stdin.end('quit\n');
      setTimeout(() => this.exited || this.proc.kill(), 2000).unref();
    }
  }
}

const FINISH_ANIMATIONS = `(() => { for (const a of document.getAnimations()) { try { a.finish(); } catch { a.cancel(); } } })()`;

// The point to act on: the centre of the element, scrolled into view the
// same way in both engines.
const POINT = (selector) => `(() => {
  const el = document.querySelector(${JSON.stringify(selector)});
  if (!el) return null;
  let r = el.getBoundingClientRect();
  if (r.top < 0 || r.left < 0 || r.bottom > innerHeight || r.right > innerWidth) {
    el.scrollIntoView({ block: 'center', inline: 'center' });
    r = el.getBoundingClientRect();
  }
  return [r.left + r.width / 2, r.top + r.height / 2];
})()`;

class Chromium {
  constructor(context, page, origin) {
    this.context = context;
    this.page = page;
    this.origin = origin;
    this.pending = 0;
    this.errors = [];
    page.on('request', () => this.pending++);
    page.on('requestfinished', () => this.pending--);
    page.on('requestfailed', () => this.pending--);
    page.on('console', (m) => {
      if (m.type() === 'error') this.errors.push(m.text());
    });
    page.on('pageerror', (e) => this.errors.push(`Uncaught ${e.name}: ${e.message}`));
  }
  async quiet() {
    const start = Date.now();
    let calm = 0;
    while (Date.now() - start < 5000) {
      await new Promise((r) => setTimeout(r, 6));
      calm = this.pending <= 0 ? calm + 1 : 0;
      if (calm >= 3) return;
    }
  }
  async advance(slices) {
    for (const ms of slices) {
      await this.quiet();
      await this.page.clock.runFor(ms);
    }
    await this.quiet();
  }
  eval(source) {
    return this.page.evaluate(source);
  }
}

function normalizeErrors(list, origin) {
  return list
    .map((m) => m.split('\n')[0].split(origin).join('ORIGIN').replace(/^Uncaught (\(in promise\) )?/, '').trim())
    .filter((m) => m !== '')
    .sort();
}

function firstDifference(x, y) {
  let i = 0;
  while (i < x.length && i < y.length && x[i] === y[i]) i++;
  const from = Math.max(0, i - 60);
  return { at: i, chromium: x.slice(from, i + 100), native: y.slice(from, i + 100) };
}

function compareState(c, k) {
  const diffs = [];
  if (c.dom !== k.dom) diffs.push({ what: 'dom', ...firstDifference(c.dom, k.dom) });
  if (JSON.stringify(c.controls) !== JSON.stringify(k.controls)) {
    const i = c.controls.findIndex((x, j) => JSON.stringify(x) !== JSON.stringify(k.controls[j]));
    diffs.push({ what: 'controls', chromium: JSON.stringify(c.controls[i] ?? c.controls.length), native: JSON.stringify(k.controls[i] ?? k.controls.length) });
  }
  for (const key of ['focus', 'title', 'location']) {
    if (c[key] !== k[key]) diffs.push({ what: key, chromium: c[key], native: k[key] });
  }
  if (Math.abs(c.scroll[0] - k.scroll[0]) > 2 || Math.abs(c.scroll[1] - k.scroll[1]) > 2) diffs.push({ what: 'scroll', chromium: c.scroll.join(','), native: k.scroll.join(',') });
  return diffs;
}

function boxRatio(c, k) {
  try {
    const r = comparePage(c, k);
    return { compared: r.compared, within1: r.abs[1], ratio: r.compared ? r.abs[1] / r.compared : 1, first: r.first ?? null, tree: r.tree?.same ?? true };
  } catch (e) {
    return { compared: 0, within1: 0, ratio: 0, error: String(e.message || e) };
  }
}

const KEY = (spec) => spec.replace(/^shift\+/i, 'Shift+').replace(/^ctrl\+/i, 'Control+').replace(/^alt\+/i, 'Alt+').replace(/^meta\+/i, 'Meta+').replace(/Space$/, ' ');

async function act(step, chromium, native) {
  const [kind, ...args] = step;
  switch (kind) {
    case 'idle':
      return;
    case 'click':
    case 'link':
    case 'hover': {
      const [pc, pk] = await Promise.all([chromium.eval(POINT(args[0])), native.point(args[0])]);
      if (!pc || !pk) throw new Error(`no element matches ${args[0]} (chromium: ${!!pc}, native: ${!!pk})`);
      if (kind === 'hover') {
        await chromium.page.mouse.move(pc[0], pc[1]);
        await native.ok(`move ${pk[0]} ${pk[1]}`);
      } else {
        await chromium.page.mouse.click(pc[0], pc[1]);
        await native.ok(`click ${pk[0]} ${pk[1]}`);
      }
      return;
    }
    case 'type': {
      // Into the focused field, or after clicking the one named.
      const text = args.length > 1 ? args[1] : args[0];
      if (args.length > 1) await act(['click', args[0]], chromium, native);
      await chromium.page.keyboard.type(text);
      await native.ok(`type ${text}`);
      return;
    }
    case 'key':
      await chromium.page.keyboard.press(KEY(args[0]));
      await native.ok(`key ${args[0]}`);
      return;
    case 'scroll':
      await chromium.eval(`window.scrollTo(${args[0]}, ${args[1]})`);
      await native.scrollTo(args[0], args[1]);
      return;
    case 'wheel':
      await chromium.page.mouse.wheel(args[0], args[1]);
      await native.ok(`scroll ${args[0]} ${args[1]}`);
      return;
    case 'resize':
      await chromium.page.setViewportSize({ width: args[0], height: args[1] });
      await native.ok(`resize ${args[0]} ${args[1]}`);
      return;
    case 'select':
      await chromium.page.selectOption(args[0], args[1]);
      await native.ok(`select ${args[0]} ${args[1]}`);
      return;
    case 'eval': {
      const [rc, rk] = await Promise.all([chromium.eval(args[0]), native.evalStep(args[0])]);
      if (JSON.stringify(rc ?? null) !== JSON.stringify(rk ?? null)) return { what: 'eval', chromium: JSON.stringify(rc ?? null).slice(0, 300), native: JSON.stringify(rk ?? null).slice(0, 300) };
      return;
    }
    case 'back':
      await chromium.eval('history.back()');
      await native.history('back');
      return;
    case 'forward':
      await chromium.eval('history.forward()');
      await native.history('forward');
      return;
    default:
      throw new Error(`unknown step ${kind}`);
  }
}

const limit = (promise, ms, what) =>
  Promise.race([promise, new Promise((_, reject) => setTimeout(() => reject(new Error(`${what} timed out after ${ms} ms`)), ms).unref())]);

async function runScenario(browser, servers, scenario, baselines) {
  const root = SITES[scenario.site];
  if (!root) return { name: scenario.name, site: scenario.site, skipped: `no dist for site ${scenario.site}` };
  if (LOGIC && !inNativeTier(root, scenario.page)) return { name: scenario.name, site: scenario.site, page: scenario.page, skipped: 'the page is in the script tier' };
  if (!servers.has(root)) servers.set(root, await serve(root));
  const origin = `http://127.0.0.1:${servers.get(root).port}`;
  const viewport = scenario.viewport || { width: 1280, height: 800 };
  const result = { name: scenario.name, site: scenario.site, page: scenario.page, steps: [] };

  // The static comparison of this page: the level the boxes of every step
  // are held to.
  const baseKey = `${scenario.site}/${scenario.page}@${viewport.width}x${viewport.height}`;
  if (!baselines.has(baseKey)) {
    const context = await browser.newContext({ javaScriptEnabled: false, viewport, deviceScaleFactor: 1, colorScheme: 'light' });
    const page = await context.newPage();
    await page.goto(origin + pagePath(scenario.page), { waitUntil: 'load' });
    await page.waitForTimeout(150);
    const c = await page.evaluate(collect, PROPS);
    await context.close();
    const engine = spawnStatic(root, scenario.page, viewport);
    let k = { elements: [] };
    try {
      k = JSON.parse(await engine.ok('boxes'));
    } finally {
      engine.close();
    }
    baselines.set(baseKey, boxRatio(c, k));
  }
  result.baseline = baselines.get(baseKey);

  // The clipboard is granted: the native engine's embedder has one.
  const context = await browser.newContext({ viewport, deviceScaleFactor: 1, colorScheme: 'light', timezoneId: 'UTC', locale: 'en-US', permissions: ['clipboard-read', 'clipboard-write'] });
  const page = await context.newPage();
  // Installed a second early and paused on the dot: the page starts at a
  // known instant however long the install took.
  await page.clock.install({ time: EPOCH - 1000 });
  await page.clock.pauseAt(EPOCH);
  await page.addInitScript({ path: DETERMINISTIC });
  const chromium = new Chromium(context, page, origin);
  const native = new Native(root, scenario.page, viewport);
  try {
    await page.goto(origin + pagePath(scenario.page), { waitUntil: 'load' });
    if (LOGIC) {
      // The page must run on its compiled logic, not as a bare document.
      const tier = await native.ok('tier');
      if (tier !== 'native' && !tier.startsWith('native without ')) throw new Error(`the runner did not start the page's compiled logic (tier: ${tier})`);
      if (tier !== 'native') result.skippedScripts = tier.slice('native without '.length);
    }
    const steps = [['idle'], ...scenario.steps];
    for (let i = 0; i < steps.length; i++) {
      const step = steps[i];
      const record = { step: step.map(String).join(' ').slice(0, 120), pass: false };
      result.steps.push(record);
      try {
        const extra = await limit(act(step, chromium, native), STEP_LIMIT_MS, 'the step');
        const slices = step[0] === 'idle' || step[0] === 'link' || step[0] === 'back' || step[0] === 'forward' ? SETTLE.idle : SETTLE.step;
        await limit(chromium.advance(slices), STEP_LIMIT_MS, 'chromium');
        for (const ms of slices) await limit(native.ok(`advance ${ms}`), STEP_LIMIT_MS, 'native');
        // CSS animations and transitions do not run on the page's clock in
        // either engine: both are compared at their end state, as the
        // static comparison does.
        await chromium.eval(FINISH_ANIMATIONS);
        await native.ok('settle');
        const [c, k] = await limit(Promise.all([chromium.eval(SNAPSHOT), native.snapshot()]), STEP_LIMIT_MS, 'the snapshot');
        const diffs = compareState(c, k);
        if (extra) diffs.push(extra);
        const cErrors = normalizeErrors(chromium.errors.splice(0), origin);
        const kConsole = JSON.parse(await native.ok('console'));
        const kErrors = normalizeErrors(kConsole.filter((e) => e.level === 3).map((e) => e.message), NATIVE_ORIGIN);
        if (JSON.stringify(cErrors) !== JSON.stringify(kErrors)) diffs.push({ what: 'console', chromium: JSON.stringify(cErrors).slice(0, 400), native: JSON.stringify(kErrors).slice(0, 400) });
        record.errors = { chromium: cErrors.length, native: kErrors.length };
        const [cb, kb] = await limit(Promise.all([chromium.page.evaluate(collect, PROPS), native.ok('boxes').then(JSON.parse)]), STEP_LIMIT_MS, 'the boxes');
        const boxes = boxRatio(cb, kb);
        record.boxes = boxes;
        // As close as the static comparison of the page, within half a
        // percentage point (the element count changes with the DOM).
        if (boxes.ratio + 0.005 < result.baseline.ratio) diffs.push({ what: 'boxes', chromium: `static ${(100 * result.baseline.ratio).toFixed(1)}%`, native: `${(100 * boxes.ratio).toFixed(1)}% of ${boxes.compared} within 1px`, first: boxes.first });
        record.diffs = diffs;
        record.pass = diffs.length === 0;
      } catch (e) {
        record.diffs = [{ what: 'error', chromium: '', native: String(e.message || e).slice(0, 400) }];
        if (native.exited || /timed out/.test(String(e.message))) break;
      }
    }
  } finally {
    native.close();
    await context.close().catch(() => {});
  }
  result.pass = result.steps.every((s) => s.pass);
  return result;
}

// The native document without its script engine, for the static baseline.
function spawnStatic(root, page, viewport) {
  const args = ['--root', root, '--page', page, '--viewport', `${viewport.width}x${viewport.height}`, '--no-scripts'];
  if (a.fonts) args.push('--fonts', a.fonts);
  const proc = spawn(a.bin, args, { stdio: ['pipe', 'pipe', 'ignore'], env: { ...process.env, TZ: 'UTC' } });
  const waiting = [];
  readline.createInterface({ input: proc.stdout }).on('line', (line) => waiting.shift()?.(line));
  return {
    ok(line) {
      return new Promise((resolve, reject) => {
        waiting.push((reply) => (reply.startsWith('ok') ? resolve(reply.slice(3)) : reject(new Error(reply))));
        proc.stdin.write(line + '\n');
      });
    },
    close() {
      proc.stdin.end('quit\n');
    },
  };
}

// Debugging aid: --probe <expr> --site <site> --page <page> [--steps <json>]
// prints the value of an expression in both engines after the steps.
if (a.probe) {
  const root = SITES[a.site || 'examples'];
  const { server, port } = await serve(root);
  const browser = await launch();
  const viewport = { width: 1280, height: 800 };
  // The clipboard is granted: the native engine's embedder has one.
  const context = await browser.newContext({ viewport, deviceScaleFactor: 1, colorScheme: 'light', timezoneId: 'UTC', locale: 'en-US', permissions: ['clipboard-read', 'clipboard-write'] });
  const page = await context.newPage();
  // Installed a second early and paused on the dot: the page starts at a
  // known instant however long the install took.
  await page.clock.install({ time: EPOCH - 1000 });
  await page.clock.pauseAt(EPOCH);
  await page.addInitScript({ path: DETERMINISTIC });
  const chromium = new Chromium(context, page, `http://127.0.0.1:${port}`);
  const native = new Native(root, a.page, viewport);
  await page.goto(`http://127.0.0.1:${port}` + pagePath(a.page), { waitUntil: 'load' });
  for (const step of [['idle'], ...JSON.parse(a.steps || '[]')]) {
    await act(step, chromium, native);
    const slices = step[0] === 'idle' ? SETTLE.idle : SETTLE.step;
    await chromium.advance(slices);
    for (const ms of slices) await native.ok(`advance ${ms}`);
  }
  console.log('chromium:', JSON.stringify(await chromium.eval(a.probe)));
  console.log('native:', JSON.stringify(await native.eval(a.probe)));
  console.log('chromium errors:', JSON.stringify(chromium.errors));
  console.log('native console:', await native.ok('console'));
  native.close();
  await browser.close();
  server.close();
  process.exit(0);
}

const scenarios = [];
for (const file of fs.readdirSync(path.join(here, 'scenarios')).sort()) {
  if (!file.endsWith('.mjs')) continue;
  const mod = await import(path.join(here, 'scenarios', file));
  const list = typeof mod.default === 'function' ? await mod.default(SITES) : mod.default;
  scenarios.push(...list);
}
const selected = scenarios.filter((s) => !a.only || s.name.includes(a.only));
fs.mkdirSync(a.out, { recursive: true });
const started = Date.now();
const servers = new Map();
const baselines = new Map();
let browser = await launch();
const results = [];
try {
  for (const scenario of selected) {
    const t = Date.now();
    let r;
    try {
      r = await limit(runScenario(browser, servers, scenario, baselines), 300000, 'the scenario');
    } catch (e) {
      r = { name: scenario.name, site: scenario.site, page: scenario.page, steps: [{ step: 'run', pass: false, diffs: [{ what: 'error', chromium: '', native: String(e.message || e).slice(0, 400) }] }], pass: false };
      await browser.close().catch(() => {});
      browser = await launch();
    }
    r.ms = Date.now() - t;
    results.push(r);
    if (r.skipped) {
      console.log(`skip ${r.name}: ${r.skipped}`);
      continue;
    }
    const passed = r.steps.filter((s) => s.pass).length;
    const first = r.steps.find((s) => !s.pass);
    console.log(`${r.pass ? 'pass' : 'FAIL'} ${r.name}: ${passed}/${r.steps.length} steps${first ? `; first: [${first.step}] ${first.diffs.map((d) => d.what).join(',')}` : ''}`);
  }
} finally {
  await browser.close().catch(() => {});
  for (const s of servers.values()) s.server.close();
}
const summary = { seconds: Math.round((Date.now() - started) / 1000), results };
fs.writeFileSync(path.join(a.out, 'results.json'), JSON.stringify(summary, null, 1));
const ran = results.filter((r) => !r.skipped);
const stepsTotal = ran.reduce((n, r) => n + r.steps.length, 0);
const stepsPassed = ran.reduce((n, r) => n + r.steps.filter((s) => s.pass).length, 0);
console.log(`${ran.filter((r) => r.pass).length}/${ran.length} scenarios, ${stepsPassed}/${stepsTotal} steps, ${summary.seconds} s`);
process.exit(0);
