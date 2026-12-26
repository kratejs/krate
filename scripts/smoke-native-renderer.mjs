// Run only from smoke-install's disposable npm installation. Opt into real
// windows on macOS or in the isolated Linux display with KRATE_SMOKE_SHOTS.
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { nativeShell, programs } from './platform-package.mjs';

const json = (path) => JSON.parse(readFileSync(path, 'utf8'));
const hash = (path) => createHash('sha256').update(readFileSync(path)).digest('hex');
const initial = 'Café 🦀 ';
const expected = initial + 'abc';
const mac = process.platform === 'darwin';
const native = ['--renderer', 'native', '--window', 'cpu'];

export async function installedNote(app, target, version) {
  const pkg = join(app, 'node_modules', '@krate', target.pkg);
  const binary = (name) => join(pkg, 'bin', name + target.ext);
  const cli = binary('krate');
  const shell = binary(nativeShell);
  const run = (args) => execFileSync(cli, args, { cwd: app, encoding: 'utf8', timeout: 180_000 });
  const build = (...options) => run(['native', 'build', '.', ...options]);
  const out = join(app, 'dist-native');
  const away = join(dirname(app), 'standalone');
  const evidence = process.env.KRATE_SMOKE_SHOTS && resolve(process.env.KRATE_SMOKE_SHOTS);
  const report = {
    platform: target.pkg, version,
    hashes: Object.fromEntries(programs.map((name) => [name, hash(binary(name))])),
    doctor: jsonDoctor(shell, app), launches: [],
  };
  assert.equal(json(join(pkg, 'package.json')).version, version);
  assert.match(readFileSync(join(pkg, 'NOTICE'), 'utf8'), /The krate program contains data of/);
  const doctor = spawnSync(cli, ['native', 'doctor', '--json'], { cwd: app, encoding: 'utf8' });
  report.cliDoctor = JSON.parse(doctor.stdout);
  assert.ok(report.cliDoctor.items.some((i) => i.name === 'krate-shell' && i.status === 'ok'));
  mkdirSync(away);
  cpSync(join(import.meta.dirname, 'fixtures', 'installed-note'), app, { recursive: true });
  build(...native);
  const manifest = json(join(out, 'app', 'app.json'));
  assert.equal(manifest.renderer, 'native');
  assert.equal(manifest.rendererWindow, 'cpu');
  assert.equal(manifest.debug, false);
  assert.ok(manifest.hostjs?.bundle);
  const release = (name, ...options) => {
    build('--release', ...options);
    const result = json(join(out, 'report.json'));
    assert.equal(result.layout, 'executable');
    assert.equal(result.targets.length, 1);
    const program = join(away, name + target.ext);
    copyFileSync(join(out, result.targets[0].binary), program);
    report.hashes[name] = hash(program);
    assert.match(execFileSync(program, ['--version'], { cwd: away, encoding: 'utf8' }), /Krate Smoke Note 1\.0\.0/);
    return program;
  };
  const standalone = release('native-note', ...native);
  const hidden = shell + '.hidden';
  renameSync(shell, hidden);
  try {
    const missing = spawnSync(cli, ['native', 'build', '.', '--release', ...native], { cwd: app, encoding: 'utf8', timeout: 180_000 });
    assert.ok(missing.status > 0, 'missing native shell must fail');
    assert.match(missing.stdout + missing.stderr, /\bKR7323\b/);
    report.missingShell = { status: missing.status, code: 'KR7323' };
  } finally {
    renameSync(hidden, shell);
  }
  const webview = release('default-note');
  if (evidence) {
    mkdirSync(evidence, { recursive: true });
    if (mac) execFileSync('swiftc', [join(import.meta.dirname, 'note-input.swift'), '-o', join(away, 'input')]);
    else assert.ok(process.platform === 'linux' && process.env.KRATE_ON_DISPLAY === '1', 'use on-display.sh for isolated X11 input');
    for (const [program, phase] of [[standalone, 'save'], [standalone, 'reopen'], [webview, 'default']]) {
      report.launches.push(await launch(program, phase, away, evidence));
    }
    writeFileSync(join(evidence, 'installed.json'), JSON.stringify(report, null, 2) + '\n');
  }
  console.log('smoke-install: native CPU and default releases, missing shell KR7323',
    JSON.stringify(report, (k, v) => k === 'steps' ? v.length : v));
}

function jsonDoctor(shell, cwd) {
  return JSON.parse(execFileSync(shell, ['--doctor'], { cwd, encoding: 'utf8' }));
}

async function launch(program, phase, dir, evidence) {
  const env = { ...process.env, HOME: dir, XDG_DATA_HOME: dir, KRATE_RENDERER_TRACE: '1' };
  const data = join(mac ? join(dir, 'Library', 'Application Support') : dir, 'org.krate.smokenote');
  const page = join(data, 'page.json');
  const note = join(data, 'note.txt');
  if (existsSync(page)) unlinkSync(page);
  if (phase === 'save') assert.ok(!existsSync(note));
  const start = performance.now();
  const child = spawn(program, [], { cwd: dir, env, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  for (const stream of [child.stdout, child.stderr]) stream.on('data', (chunk) => { log += chunk; });
  const wait = async (check) => {
    for (let i = 0; i < 400; i++) {
      if (check()) return;
      if (child.exitCode !== null || child.signalCode !== null) break;
      await delay(50);
    }
    throw new Error(phase + ' failed waiting for ' + check + '\n' + log);
  };
  const observed = () => {
    try { return json(page); } catch { return undefined; } // The host can still be writing.
  };
  const tool = (file, ...args) => execFileSync(file, args, { timeout: 10_000, encoding: 'utf8' }).trim();
  const pid = String(child.pid);
  try {
    const backend = phase === 'default' ? 'renderer=webview window=system' : 'renderer=native window=cpu';
    await wait(() => log.includes(backend) && observed());
    const startupMs = Math.round(performance.now() - start);
    const steps = [];
    const check = async (action, focus, value, displayed) => {
      let state;
      await wait(() => {
        state = observed();
        return state?.action === action;
      });
      steps.push(state);
      assert.equal(/KrateNative\/.*QuickJS/.test(state.agent), phase !== 'default', state.agent);
      assert.equal(state.location, '/');
      assert.equal(state.focus, focus, action);
      assert.equal(state.value, value, action);
      assert.equal(state.displayed, displayed, action);
      assert.deepEqual(state.errors, [], action);
      assert.match(state.dom, /<h1>Desktop note<\/h1>/);
      if (action === 'ArrowRight') assert.deepEqual(state.selection, [value.length, value.length]);
    };
    await check('loaded', 'body', initial, phase === 'save' ? '' : expected);
    await delay(1000);
    const idleRssKiB = Number(tool('ps', '-o', 'rss=', '-p', pid));
    assert.ok(idleRssKiB > 0);
    const key = (...codes) => tool(join(dir, 'input'), pid, ...codes);
    const x = (...args) => tool('xdotool', ...args);
    const id = mac ? key() : x('search', '--sync', '--onlyvisible', '--name', '^Krate Smoke Note$');
    assert.match(id, /^\d+$/);
    if (!mac) x('windowactivate', '--sync', id);
    if (phase === 'save') {
      // Acknowledge each key in the child before issuing the next one.
      const press = async (code, sym, action, focus, value, displayed = '') => {
        if (mac) key(code);
        else x('key', sym);
        await check(action, focus, value, displayed);
      };
      await press('48', 'Tab', 'Tab', 'text', initial);
      await press('124', 'Right', 'ArrowRight', 'text', initial);
      await press('0', 'a', 'a', 'text', initial + 'a');
      await press('11', 'b', 'b', 'text', initial + 'ab');
      await press('8', 'c', 'c', 'text', expected);
      await press('48', 'Tab', 'Tab', 'save', expected);
      await press('49', 'space', 'saved', 'save', expected, expected);
    }
    assert.deepEqual(readFileSync(note), Buffer.from(expected));
    assert.equal(observed().displayed, expected);
    const file = join(evidence, phase + '.png');
    if (mac) tool('screencapture', '-xo', '-l', id, file);
    else tool('import', '-window', id, file);
    assert.ok(statSync(file).size > 1024);
    if (mac) key(phase === 'default' ? 'quit' : '53');
    else x('key', 'alt+F4');
    await wait(() => child.exitCode !== null);
    assert.equal(child.exitCode, 0, log);
    const { agent, displayed } = steps.at(-1);
    return { phase, backend, startupMs, idleRssKiB, agent, displayed, steps, sha256: hash(file) };
  } finally {
    if (child.exitCode === null) child.kill('SIGKILL');
    writeFileSync(join(evidence, phase + '.log'), log);
  }
}
