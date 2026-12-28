// macOS, from the repository root after building the workspace JS packages and
// krate-cli: node scripts/native-example-input.mjs [path/to/krate-rs]
// Compile the normal shell with process-local AppKit input linked ONLY into an
// example binary. Exercise real window callbacks, the launch socket, path grants,
// hydrated QuickJS pages and the Go and TypeScript hosts. No global input or
// clipboard access. Set KRATE_SMOKE_SHOTS to save the per-step scriptdiff
// states as examples.json alongside the installed-note evidence.
// Set KRATE_EXAMPLE_CHROMIUM=1 to replay the same Tasks steps in
// Playwright Chromium, using a separate instance of the real host.
// Set KRATE_LONG_HOME=1 to repeat the file handoff with a 105-byte home.
// All fixtures, HOME directories and app builds are temporary.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { launch, poll } from '../packages/app/dist/driver.js';
import { readFrames } from '../packages/app/dist/wire.js';

assert.equal(process.platform, 'darwin', 'this input fixture needs AppKit');
const repo = fileURLToPath(new URL('../', import.meta.url));
const debug = resolve(process.env.CARGO_TARGET_DIR ?? join(repo, 'target'), 'debug');
const cli = resolve(process.argv[2] ?? join(debug, 'krate-rs'));
const shell = join(debug, 'examples/native-input');
// Keep the Unix socket path short even when the macOS temporary directory is long.
const root = realpathSync(mkdtempSync('/tmp/krate-examples-'));
const input = join(root, 'input');
const home = join(root, 'home');
const evidence = process.env.KRATE_SMOKE_SHOTS;
const scriptdiff = readFileSync(join(repo, 'crates/krate-script/tools/scriptdiff/snapshot.js'), 'utf8');
const steps = [];
const env = { HOME: home, XDG_RUNTIME_DIR: home, KRATE_APPKIT_INPUT: input };

function run(program, ...args) {
  execFileSync(program, args, { cwd: repo, stdio: 'inherit' });
}

function build(name) {
  const out = join(root, name);
  const config = join(root, name + '.config.ts');
  const base = join(repo, 'examples', 'native-' + name, 'krate.config.ts');
  writeFileSync(config, `import base from ${JSON.stringify(base)};
    export default { ...base, native: { ...base.native, renderer: 'native', scripts: { compile: 'never' } } };`);
  run(cli, 'native', 'build', 'examples/native-' + name, '--config', config,
    '--window', 'cpu', '--shell', shell, '--out', out);
  const appDir = join(out, 'app');
  const manifest = JSON.parse(readFileSync(join(appDir, 'app.json'), 'utf8'));
  assert.equal(manifest.renderer, 'native');
  assert.equal(manifest.rendererWindow, 'cpu');
  assert.equal(manifest.logic, undefined);
  assert.ok(!existsSync(join(appDir, 'logic.json')));
  return appDir;
}

async function send(command) {
  writeFileSync(input + '.tmp', JSON.stringify(command));
  renameSync(input + '.tmp', input);
  const reply = input + '.reply';
  await poll(async () => existsSync(reply));
  assert.equal(readFileSync(reply, 'utf8'), 'ok');
  rmSync(reply);
}

async function calls(page, name) {
  const bytes = await page.evaluate(async () => {
    const response = await fetch('/__krate/dev/events');
    return Array.from(new Uint8Array(await response.arrayBuffer()));
  });
  const result = [];
  for await (const { ev } of readFrames(new Response(Uint8Array.from(bytes)).body)) {
    if (ev.kind === 'call' && ev.fn === name) result.push(ev.code ?? 'ok');
  }
  return result;
}

// The driver records uncaught and runtime errors. Keep explicit console
// errors as well, including those from a handler that catches its own error.
async function watch(page) {
  await page.evaluate(() => {
    const errors = globalThis.__fixtureErrors = [];
    const log = console.error;
    console.error = (...args) => {
      errors.push(args.map(String).join(' '));
      log.apply(console, args);
    };
  });
}

async function record(page, action, { focus = 'body', location = '/', values = [], ...details } = {}) {
  const state = await page.evaluate(scriptdiff);
  const errors = await page.errors();
  const consoleErrors = await page.evaluate(() => globalThis.__fixtureErrors);
  steps.push({ action, ...state, errors, consoleErrors, ...details });
  assert.deepEqual(errors, [], action);
  assert.deepEqual(consoleErrors, [], action);
  assert.equal(state.location, location, action);
  assert.deepEqual(state.controls.map(c => c.value), values, action);
  assert.ok(await page.evaluate(sel => document.activeElement?.matches(sel), focus),
    action + ' expected focus on ' + focus + ', got ' + state.focus);
  return state;
}

async function taskSteps(page, capture) {
  const seed = { id: 1, title: 'Read the Krate Native docs', done: false };
  const added = { id: 2, title: 'Buy milk', done: false };
  const check = async (action, focus, tasks, value = '', error = '') => {
    const count = 'Open tasks: ' + tasks.filter(t => !t.done).length;
    const labels = tasks.map(t => (t.done ? 'done ' : 'open ') + t.title);
    await poll(async () => {
      assert.deepEqual(await page.evaluate(() => ({
        count: document.getElementById('open')?.textContent,
        labels: Array.from(document.querySelectorAll('#list li'), el => el.textContent),
        error: document.getElementById('error')?.textContent,
      })), { count, labels, error });
      return true;
    });
    await capture(action, { focus, values: [value] }, tasks);
  };
  await check('loaded', 'body', [seed]);
  await page.click('#greet');
  await poll(async () => {
    const greeting = await page.evaluate(() => document.getElementById('greeting')?.textContent);
    assert.equal(greeting, 'Hello, world, from the host.', 'missing host greeting');
    return true;
  });
  await check('greet', '#greet', [seed]);
  await page.fill('#title', added.title);
  await check('fill', '#title', [seed], added.title);
  const preloads = await page.evaluate(() => document.head.querySelectorAll('link[rel="modulepreload"]').length);
  await page.click('#add');
  // Hover can warm the new route at different times on the two hosts.
  // Request the same prefetch in both and wait for its module preload before
  // comparing the full document and its interactive state.
  await poll(() => page.evaluate(async () => {
    const link = document.querySelector('#list a[href="/tasks/2"]');
    if (!link) return false;
    await globalThis[Symbol.for('krate.router')].prefetch(link.href);
    return true;
  }));
  await poll(() => page.evaluate(
    count => document.head.querySelectorAll('link[rel="modulepreload"]').length > count, preloads,
  ));
  await check('add', '#add', [seed, added]);
  const toggle = '#list li:last-child .toggle';
  await page.click(toggle);
  await check('complete', toggle, [seed, { ...added, done: true }]);
  await page.click(toggle);
  await check('reopen', toggle, [seed, added]);
  await page.click('#missing');
  await check('missing', '#missing', [seed, added], '', 'not_found: no task 9999');
  await page.click('#list li:last-child a');
  await poll(async () => {
    const detail = await page.evaluate(() => [
      document.getElementById('heading')?.textContent, document.getElementById('title')?.textContent,
    ]);
    assert.deepEqual(detail, ['Task 2', added.title], 'missing task detail');
    return true;
  });
  await capture('detail', { focus: 'main', location: '/tasks/2' });
  await page.click('#back');
  await check('back', 'main', [seed, added]);
}

async function tasks() {
  const appDir = build('tasks');
  const app = await launch({ shell, appDir, env: { ...env, KRATE_RENDERER_TRACE: '1' } });
  const reference = [];
  try {
    const page = app.page();
    await page.waitFor('#list li');
    await watch(page);
    const ua = await page.evaluate(() => navigator.userAgent);
    assert.match(app.logs().join('\n'), /renderer=native window=cpu/);
    assert.match(ua, /KrateNative\/\S+ QuickJS/);
    await taskSteps(page, async (action, expected, tasks) => {
      const host = tasks && await page.call('src/lib/tasks.List');
      if (tasks) assert.deepEqual(host, tasks, action);
      const state = await record(page, 'tasks/' + action, { ...expected, host });
      reference.push({ action, ...state });
    });
    assert.deepEqual(await calls(page, 'src/lib/notes.host.greet'), ['ok']);
    assert.deepEqual(await calls(page, 'src/lib/tasks.Add'), ['ok']);
    assert.deepEqual(await calls(page, 'src/lib/tasks.Toggle'), ['ok', 'ok', 'not_found']);
    assert.deepEqual(await calls(page, 'src/lib/tasks.Get'), ['ok']);
    console.log('tasks', app.logs(), ua, 'one greeting, one add, two toggles, one handled error and one detail');
  } finally {
    await app.close();
  }
  if (process.env.KRATE_EXAMPLE_CHROMIUM === '1') await compareTasks(appDir, reference);
}

// Browser mode creates its own loopback session. Keep the one-use sign-in
// URL out of the evidence and compare unmodified scriptdiff states.
async function compareTasks(appDir, reference) {
  const { chromium } = await import('playwright');
  const browser = await chromium.launch();
  const child = spawn(shell, ['--browser', '--dev', appDir], {
    env: { ...process.env, HOME: join(root, 'browser'), KRATE_TEST: '1' },
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  const stopped = once(child, 'exit');
  const states = [];
  const errors = [];
  try {
    const lines = createInterface({ input: child.stdout });
    const [line] = await once(lines, 'line', { signal: AbortSignal.timeout(30_000) });
    assert.ok(line.startsWith('url http://127.0.0.1:'), 'expected a local app URL');
    const page = await browser.newPage({ viewport: { width: 960, height: 640 } });
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
    await page.goto(line.slice(4), { waitUntil: 'domcontentloaded' });
    await taskSteps(page, async action => {
      const state = { action, ...await page.evaluate(scriptdiff) };
      states.push(state);
      assert.deepEqual(errors, [], action);
      assert.deepEqual(state, reference[states.length - 1], action);
    });
    assert.equal(states.length, reference.length);
  } finally {
    // The page may still have a streaming request open. Disconnect the
    // browser before stopping the host and retain any late console errors.
    try {
      await browser.close();
    } finally {
      child.stdin.end('quit\n');
      const timeout = setTimeout(() => child.kill(), 5000);
      try {
        await stopped;
      } finally {
        clearTimeout(timeout);
        if (evidence) {
          mkdirSync(evidence, { recursive: true });
          writeFileSync(join(evidence, 'chromium.json'), JSON.stringify({ version: browser.version(), states, errors }, null, 2) + '\n');
        }
      }
    }
  }
  assert.deepEqual(errors, [], 'Chromium task session');
  console.log('matched', states.length, 'task steps in Chromium', browser.version());
}

async function files(appDir, fileEnv, prefix) {
  const [first, second, drop, denied] = ['launch', 'second launch', 'drop', 'sibling'].map(text => {
    const path = join(root, text + '.krnote');
    writeFileSync(path, text);
    return path;
  });
  // The driver normally launches with just --dev and appDir. Pass a real
  // document argument and keep the driver connected to the same process.
  const wrapper = join(root, 'launch');
  writeFileSync(wrapper, '#!/bin/sh\nexec "$SHELL_UNDER_TEST" "$@" "$DOCUMENT"\n', { mode: 0o700 });
  const app = await launch({ shell: wrapper, appDir, env: { ...fileEnv, SHELL_UNDER_TEST: shell, DOCUMENT: first } });
  try {
    const page = app.page();
    await page.waitFor('#opened li');
    await watch(page);
    const rows = [
      ['opened', first + ' => launch'],
      ['opened', second + ' => second launch'],
      ['dropped', drop + ' => drop'],
    ];
    const check = async (action, count, denied = false) => {
      const reads = await calls(page, 'krate/fs.readText');
      const expected = new Array(count).fill('ok');
      if (denied) expected.push('permission_denied');
      assert.deepEqual(reads, expected);
      assert.deepEqual(await page.evaluate(() =>
        Array.from(document.querySelectorAll('li'), l => [l.parentElement.id, l.textContent])), rows.slice(0, count));
      assert.equal(await page.text('#problems'), '');
      await record(page, prefix + action, { reads });
    };
    await check('launch', 1);
    execFileSync(shell, ['--dev', appDir, second], { env: { ...process.env, ...fileEnv }, timeout: 10_000 });
    await page.waitFor(() => document.querySelectorAll('#opened li').length === 2);
    await check('second-launch', 2);
    await send({ file: drop });
    await page.waitFor('#dropped li');
    await check('drop', 3);
    await assert.rejects(page.call('krate/fs.readText', denied), {
      code: 'permission_denied', data: { permission: 'fs', reason: 'outside_scope', path: denied },
    });
    await check('denied', 3, true);
    console.log('files', rows, 'sibling denied outside scope', app.logs());
  } finally {
    await app.close();
  }
}

async function views() {
  const app = await launch({ shell, appDir: build('views'), env });
  try {
    await app.waitForViewCount(4, { timeout: 30_000 });
    const main = app.page();
    await main.waitFor(() => document.getElementById('loaded')?.textContent.includes('toolbar'));
    // Only the log has narrower permissions and a scoped route.
    const routes = { toolbar: '/toolbar', sidebar: '/sidebar', main: '/', log: '/log?__krate_win=log' };
    const ids = Object.keys(routes);
    for (const id of ids) await watch(app.page(id));
    const draft = 'li:nth-child(2) button';
    const recordViews = async (action, size) => {
      for (const id of ids) {
        await record(app.page(id), 'views/' + action + '/' + id, {
          location: routes[id],
          focus: action === 'message' && id === 'sidebar' ? draft : 'body',
          size,
        });
      }
    };
    // Read dimensions from each page, in CSS pixels. Wait for the layout
    // change to reach all four views before making the next gesture.
    const size = id => app.page(id).evaluate('[innerWidth, innerHeight]');
    const divider = 6; // Native renderer splitters are six CSS pixels wide.
    const check = async (label, reached) => {
      let current;
      await poll(async () => {
        const [[w, bar], [side, h], [width, height], [logWidth, log]] =
          await Promise.all(ids.map(size));
        current = { w, h: h + bar, bar, side, width, height, log };
        return reached(current) && side + width + divider === w && width === logWidth && height + log + divider === h;
      });
      const { bar, side, width, height, log } = current;
      assert.equal(bar, 40);
      assert.ok(side >= 180 && width >= 240 && height >= 120 && log >= 90, JSON.stringify(current));
      await recordViews(label, current);
      console.log(label, JSON.stringify(current));
      return current;
    };
    let p = await check('initial', s => s.bar === 40);
    await send({ from: [p.side + divider / 2, 100], to: [1, 100] });
    p = await check('left', s => s.side === 180);
    await send({ from: [p.side + divider / 2, 100], to: [p.w - 1, 100] });
    p = await check('right', s => s.width === 240);
    const x = p.w - 100;
    await send({ from: [x, p.bar + p.height + divider / 2], to: [x, 1] });
    p = await check('top', s => s.height === 120);
    await send({ from: [x, p.bar + p.height + divider / 2], to: [x, p.h - 1] });
    await check('bottom', s => s.log === 90);
    await main.call('krate/window.setSize', 'main', 800, 550);
    p = await check('resize', s => s.w === 800 && s.h === 550);
    const log = app.page('log');
    await app.page('sidebar').click(draft);
    await log.waitFor(() => document.getElementById('lines')?.textContent.includes('picked'));
    await recordViews('message', p);
    const lines = (await log.text('#lines')).split('\n').filter(line => line.includes('picked'));
    assert.deepEqual(lines, ['sidebar: picked Drafts']);
    console.log('log', lines);
  } finally {
    await app.close();
  }
}

try {
  mkdirSync(home);
  const object = join(root, 'input.o');
  run('clang', '-fobjc-arc', '-fblocks', '-c', 'scripts/native-example-input.m', '-o', object);
  run('cargo', 'rustc', '--locked', '-p', 'krate-native-shell', '--example', 'native-input', '--', '-C', 'link-arg=' + object);
  await tasks();
  const appDir = build('files');
  await files(appDir, env, 'files/');
  if (process.env.KRATE_LONG_HOME === '1') {
    const longHome = join(root, 'h'.repeat(104 - Buffer.byteLength(root)));
    const privateTemp = join(root, 'temp');
    mkdirSync(longHome, { mode: 0o700 });
    mkdirSync(privateTemp, { mode: 0o700 });
    assert.equal(Buffer.byteLength(longHome), 105);
    console.log('second launch with a 105-byte home and no runtime directory');
    await files(appDir, { ...env, HOME: longHome, XDG_RUNTIME_DIR: '', TMPDIR: privateTemp }, 'long-home/');
  }
  await views();
  console.log('verified', steps.length, 'hydrated page states');
} finally {
  rmSync(root, { recursive: true, force: true });
  if (evidence) {
    mkdirSync(evidence, { recursive: true });
    writeFileSync(join(evidence, 'examples.json'), JSON.stringify(steps, null, 2) + '\n');
  }
}
