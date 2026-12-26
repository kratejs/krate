// macOS, from the repository root after building the workspace JS packages and
// krate-cli: node scripts/native-example-input.mjs [path/to/krate-rs]
// Compile the normal shell with process-local AppKit input linked ONLY into an
// example binary. Exercise real window callbacks, the launch socket, path grants,
// hydrated QuickJS pages and the Go and TypeScript hosts. No global input or
// clipboard access. All fixtures, HOME directories and app builds are temporary.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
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

async function tasks() {
  const app = await launch({ shell, appDir: build('tasks'), env: { KRATE_RENDERER_TRACE: '1' } });
  try {
    const page = app.page();
    await page.waitFor('#list li');
    const ua = await page.evaluate(() => navigator.userAgent);
    assert.match(app.logs().join('\n'), /renderer=native window=cpu/);
    assert.match(ua, /KrateNative\/\S+ QuickJS/);
    await page.click('#greet');
    await page.waitFor(() => document.getElementById('greeting')?.textContent === 'Hello, world, from the host.');
    assert.deepEqual(await calls(page, 'src/lib/notes.host.greet'), ['ok']);
    assert.deepEqual(await page.errors(), []);
    console.log('tasks', app.logs(), ua, await page.text('#greeting'), 'once, no compiled pages');
  } finally {
    await app.close();
  }
}

async function files() {
  const appDir = build('files');
  const [first, second, drop, denied] = ['launch', 'second launch', 'drop', 'sibling'].map(text => {
    const path = join(root, text + '.krnote');
    writeFileSync(path, text);
    return path;
  });
  // The driver normally launches with just --dev and appDir. Pass a real
  // document argument and keep the driver connected to the same process.
  const wrapper = join(root, 'launch');
  writeFileSync(wrapper, '#!/bin/sh\nexec "$SHELL_UNDER_TEST" "$@" "$DOCUMENT"\n', { mode: 0o700 });
  const app = await launch({ shell: wrapper, appDir, env: { ...env, SHELL_UNDER_TEST: shell, DOCUMENT: first } });
  try {
    const page = app.page();
    await page.waitFor('#opened li');
    assert.equal(await page.text('#opened li'), first + ' => launch');
    execFileSync(shell, ['--dev', appDir, second], { env: { ...process.env, ...env }, timeout: 10_000 });
    await page.waitFor(() => document.querySelectorAll('#opened li').length === 2);
    await send({ file: drop });
    await page.waitFor('#dropped li');
    await assert.rejects(page.call('krate/fs.readText', denied), {
      code: 'permission_denied', data: { permission: 'fs', reason: 'outside_scope', path: denied },
    });
    assert.deepEqual(await calls(page, 'krate/fs.readText'), ['ok', 'ok', 'ok', 'permission_denied']);
    const rows = await page.evaluate(() => Array.from(document.querySelectorAll('li'), l => [l.parentElement.id, l.textContent]));
    assert.deepEqual(rows, [
      ['opened', first + ' => launch'],
      ['opened', second + ' => second launch'],
      ['dropped', drop + ' => drop'],
    ]);
    assert.equal(await page.text('#problems'), '');
    assert.deepEqual(await page.errors(), []);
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
    // Read dimensions from each page, in CSS pixels. Wait for the layout
    // change to reach all four views before making the next gesture.
    const size = id => app.page(id).evaluate('[innerWidth, innerHeight]');
    const divider = 6; // Native renderer splitters are six CSS pixels wide.
    const check = async (label, reached) => {
      let current;
      await poll(async () => {
        const [[w, bar], [side, h], [width, height], [logWidth, log]] =
          await Promise.all(['toolbar', 'sidebar', 'main', 'log'].map(size));
        current = { w, h: h + bar, bar, side, width, height, log };
        return reached(current) && side + width + divider === w && width === logWidth && height + log + divider === h;
      });
      const { bar, side, width, height, log } = current;
      assert.equal(bar, 40);
      assert.ok(side >= 180 && width >= 240 && height >= 120 && log >= 90, JSON.stringify(current));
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
    await check('resize', s => s.w === 800 && s.h === 550);
    const log = app.page('log');
    await app.page('sidebar').click('li:nth-child(2) button');
    await log.waitFor(() => document.getElementById('lines')?.textContent.includes('picked'));
    for (const { id } of await app.views()) assert.deepEqual(await app.page(id).errors(), [], id);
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
  await files();
  await views();
} finally {
  rmSync(root, { recursive: true, force: true });
}
