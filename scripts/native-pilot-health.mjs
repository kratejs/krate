// Run with a built native package, matching SDK packages and Playwright Chromium.
// The app, update state and HOME are all disposable. Never point at a real feed.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { chromium } from 'playwright';
import { decodeFrames } from '../packages/app/dist/wire.js';

assert.ok(process.argv[2], 'node scripts/native-pilot-health.mjs <platform-package> [packages]');
const pkg = resolve(process.argv[2]);
const packages = resolve(process.argv[3] ?? 'packages');
const mac = process.platform === 'darwin';
const suffix = process.platform === 'win32' ? '.exe' : '';
const cli = join(pkg, 'bin', 'krate' + suffix);
const shell = join(pkg, 'bin', 'krate-shell-native' + suffix);
const id = 'org.krate.pilotnote';
const title = 'Pilot Note';
const saved = 'Café 🦀 — saved before the update';
// Rust canonicalizes the running program before comparing the saved install
// path. The Windows TEMP directory can contain a short name or different case.
const scratch = mkdtempSync(join(mac ? '/tmp' : tmpdir(), 'krate-pilot-'));
const fresh = realpathSync.native(scratch);
if (process.platform === 'win32') {
  console.error('Native path resolution changed the temporary path:', realpathSync(scratch) !== fresh);
}
const project = join(fresh, 'project');
const output = join(project, 'dist-native');
const json = p => JSON.parse(readFileSync(p, 'utf8'));
const digest = p => createHash('sha256').update(readFileSync(p)).digest('hex');
const environment = home => {
  const env = { ...process.env };
  for (const name of Object.keys(env)) if (name.startsWith('KRATE_')) delete env[name];
  for (const name of ['APPDATA','LOCALAPPDATA','HOME','USERPROFILE','XDG_DATA_HOME','XDG_CONFIG_HOME',
    'XDG_RUNTIME_DIR','XDG_CACHE_HOME','XDG_STATE_HOME','TMP','TEMP','TMPDIR']) env[name] = home;
  return { ...env, KRATE_RENDERER_TRACE: '1', KRATE_UPDATER_HEALTH_GRACE_MS: '0', KRATE_UPDATER_ROLLBACK_NO_RELAUNCH: '1' };
};

function build() {
  cpSync(join(import.meta.dirname, 'fixtures/pilot-note'), project, { recursive: true });
  for (const part of ['core','runtime','app']) {
    const from = join(packages, part);
    const to = join(project, 'node_modules/@krate', part);
    cpSync(join(from, 'dist'), join(to, 'dist'), { recursive: true });
    copyFileSync(join(from, 'package.json'), join(to, 'package.json'));
  }
  writeFileSync(join(project, 'package.json'), JSON.stringify({name: 'pilot-note', private: true, type: 'module'}));
  const options = { cwd: project, encoding: 'utf8', env: environment(fresh), timeout: 120_000 };
  const key = join(fresh, 'throwaway.key');
  const result = execFileSync(cli, ['native', 'keygen', '--key-out', key], options);
  const publicKey = /publicKey: "([^"]+)"/.exec(result)?.[1];
  assert.ok(publicKey, 'expected a public test key');
  const config = join(project, 'krate.config.ts');
  const template = readFileSync(config, 'utf8').replace('TEST_PUBLIC_KEY', publicKey);
  const releases = {};
  for (const version of ['1.0.0', '1.1.0']) {
    writeFileSync(config, template.replace("version: '1.1.0'", "version: '" + version + "'"));
    execFileSync(cli, ['native','build','.', '--release','--renderer','native','--window','cpu','--shell',shell], options);
    const report = json(join(output, 'report.json'));
    assert.equal(report.layout, 'executable');
    const built = join(fresh, 'built-' + version + suffix);
    copyFileSync(join(output, report.targets[0].binary), built);
    assert.equal(execFileSync(built, ['--version'], options).trim(), title + ' ' + version);
    releases[version] = built;
  }
  return { releases, template, key };
}

function install(mode, releases) {
  const dir = join(fresh, mode);
  const home = join(dir, 'home');
  const data = join(home, mac ? 'Library/Application Support' : '', id);
  const state = join(data, 'updater/state.json');
  mkdirSync(dirname(state), { recursive: true });
  const target = join(dir, title + (mac ? '.app' : ''));
  const previous = mac ? join(dir, '.' + title + '.app.prev') : join(target, '.krate-prev');
  const file = name => join(name, mac ? 'Contents/MacOS' : '', title + suffix);
  const program = file(target);
  mkdirSync(dirname(program), { recursive: true });
  copyFileSync(releases['1.1.0'], program);
  if (mode !== 'ordinary') {
    mkdirSync(dirname(file(previous)), { recursive: true });
    copyFileSync(releases['1.0.0'], file(previous));
    const prev = { kind: mac ? 'bundle' : 'tree', target: realpathSync.native(target),
      exe: realpathSync.native(program), dir: realpathSync.native(previous) };
    if (!mac) Object.assign(prev, { placed: [basename(program)], trashed: [basename(program)] });
    writeFileSync(state, JSON.stringify({ phase: 'pending', starts: 0, from: '1.0.0', to: '1.1.0', prev }));
  }
  const note = join(data, 'note.txt');
  const opened = join(data, 'opened.txt');
  const marker = join(data, 'confirmed.txt');
  // The previous version may have been installed by an earlier upgrade.
  if (mode === 'healthy') writeFileSync(marker, '1.0.0');
  if (mode === 'read-failure') mkdirSync(note);
  else if (mode !== 'missing-failure') writeFileSync(note, saved);
  if (mode === 'host-failure') mkdirSync(opened);
  return { home, program, state, note, opened, marker, previous };
}

function pending({state,previous}) {
  const s = json(state);
  assert.equal(s.phase,'pending');
  assert.equal(s.starts,1);
  assert.ok(existsSync(previous));
}

async function session(app, use, devFeed) {
  const child = spawn(app.program, devFeed ? ['--browser', '--dev'] : ['--browser'], { cwd: fresh, env: {...environment(app.home), ...devFeed}, stdio: ['pipe','pipe','pipe'] });
  const ended = once(child, 'exit');
  const lines = createInterface({ input: child.stdout });
  let errors = '';
  let finished = false;
  child.stderr.on('data', chunk => { errors += chunk; });
  try {
    const line = await Promise.race([
      once(lines,'line',{signal: AbortSignal.timeout(30_000)}).then(x => x[0]),
      ended.then(() => { throw new Error('app stopped before serving a page ' + errors); }),
    ]);
    assert.match(line, /^url http:\/\/127\.0\.0\.1:/);
    try {
      await use(line.slice(4));
    } catch (error) {
      if (errors.includes('the record of an update is not about this app')) {
        console.error('The updater ignored a record for a different installation.');
      }
      throw error;
    }
    finished = true;
  } finally {
    // run_browser observes SIGTERM on Unix. Distributed apps do not expose
    // stdin controls, and app.quit requires a desktop window.
    child.kill('SIGTERM');
    const timer = setTimeout(() => child.kill('SIGKILL'), 5000);
    try {
      const [exit, signal] = await ended;
      if (finished && process.platform !== 'win32') {
        assert.equal(signal, null);
        assert.equal(exit, 0, errors);
      }
    } finally { clearTimeout(timer); lines.close(); }
  }
}

async function trial(browser, mode, releases) {
  const app = install(mode, releases);
  const calls = [];
  const errors = [];
  const page = await browser.newPage({ javaScriptEnabled: mode !== 'served-only' });
  page.on('pageerror', e => errors.push(e.message));
  page.on('request', req => {
    if (!req.url().endsWith('/__krate/call')) return;
    for (const frame of decodeFrames(req.postDataBuffer())) {
      for (const call of frame.calls) calls.push(call.fn);
    }
  });
  try {
    await session(app, async url => {
      if (mode !== 'ordinary') pending(app);
      await page.goto(url, { waitUntil: 'domcontentloaded' });
      await page.locator('#state').waitFor({ state: 'attached' });
      if (mode === 'served-only') {
        await sleep(500);
        assert.equal(await page.locator('#state').textContent(), 'Opening');
        assert.deepEqual(calls, []);
      } else {
        const bad = mode.endsWith('-failure');
        await page.waitForFunction(label => document.getElementById('state')?.textContent === label,
          bad ? 'Could not open this note' : 'Ready', { timeout: 12_000 });
        assert.equal(await page.locator('#save').isDisabled(), bad);
        if (!bad) {
          assert.equal(await page.locator('#note').inputValue(), saved);
          assert.equal(readFileSync(app.opened, 'utf8'), 'ok');
          if (mode === 'healthy') {
            const s = json(app.state);
            assert.equal(s.phase, '');
            assert.equal(s.starts, 0);
            assert.ok(!existsSync(app.previous));
            await page.reload();
            await page.waitForFunction(() => document.getElementById('state')?.textContent === 'Ready');
          }
        }
      }
      if (!['healthy','ordinary'].includes(mode)) pending(app);
      await page.close();
    });
  } finally { if (!page.isClosed()) await page.close(); }
  assert.deepEqual(errors, []);
  const load = 'src/lib/note.host.load';
  const opened = 'src/lib/note.host.opened';
  const status = 'krate/updater.status';
  const mark = 'krate/updater.markHealthy';
  const expected = {
    'served-only': [],
    'read-failure': [load],
    'host-failure': [load, opened],
    'missing-failure': [load, opened, status],
    healthy: [load, opened, status, mark, 'src/lib/note.host.confirmed', load, opened, status],
    ordinary: [load, opened, status],
  };
  assert.deepEqual(calls, expected[mode], mode);
  const confirmations = calls.filter(fn => fn === mark).length;
  if (mode === 'healthy') assert.equal(readFileSync(app.marker, 'utf8'), '1.1.0');
  else assert.ok(!existsSync(app.marker), 'unexpected update confirmation');
  if (!['read-failure', 'missing-failure'].includes(mode)) assert.equal(readFileSync(app.note, 'utf8'), saved);
  const phase = existsSync(app.state) ? json(app.state).phase : 'absent';
  const result = { mode, calls, confirmations, phase, errors };
  if (!['healthy', 'ordinary'].includes(mode)) {
    pending(app);
    // A second start with the same installed executable must reinstate
    // the actual previous binary and leave any readable document intact.
    const opts = { cwd: fresh, env: environment(app.home), encoding: 'utf8', timeout: 15000, stdio: 'pipe' };
    execFileSync(app.program, ['--browser'], opts);
    const after = json(app.state);
    assert.equal(after.phase, 'rolled_back');
    assert.equal(after.event.failed, '1.1.0');
    assert.equal(after.event.restored, '1.0.0');
    assert.deepEqual(after.failed, ['1.1.0']);
    assert.equal(digest(app.program), digest(releases['1.0.0']));
    assert.equal(execFileSync(app.program, ['--version'], opts).trim(), title + ' 1.0.0');
    if (!['read-failure', 'missing-failure'].includes(mode)) assert.equal(readFileSync(app.note, 'utf8'), saved);
    result.rollback = { phase: after.phase, version: after.event.restored, excluded: after.failed };
  }
  return result;
}

// Exercise the same app with QuickJS and the CPU window. Browser mode
// above lets us inspect protocol calls without enabling developer tools.
async function nativeWindow(releases) {
  const app = install('native', releases);
  const frames = join(app.home, 'frames.jsonl');
  const env = { ...environment(app.home), KRATE_FRAME_LOG: frames };
  const processApp = spawn(app.program, [], { cwd: fresh, env, stdio: ['ignore', 'ignore', 'pipe'] });
  let trace = '';
  processApp.stderr.on('data', chunk => { trace += chunk; });
  const ended = once(processApp, 'exit');
  try {
    const deadline = Date.now() + 15000;
    // State is persisted before the old installation is removed. Receipt
    // of the host marker requires both the real call and its resolution.
    while (Date.now() < deadline && processApp.exitCode === null) {
      if (existsSync(app.marker) && readFileSync(app.marker, 'utf8') === '1.1.0' &&
          !existsSync(app.previous) && json(app.state).phase === '') break;
      await sleep(50);
    }
    assert.equal(readFileSync(app.marker, 'utf8'), '1.1.0');
    assert.match(trace, /renderer=native window=cpu/);
    const state = json(app.state);
    assert.equal(state.phase, '', trace);
    assert.equal(state.starts, 0);
    assert.equal(existsSync(app.previous), false);
    assert.equal(readFileSync(app.opened, 'utf8'), 'ok');
    assert.equal(readFileSync(app.note, 'utf8'), saved);
    assert.equal(processApp.exitCode, null);
  } finally {
    processApp.kill('SIGTERM');
    const timer = setTimeout(() => processApp.kill('SIGKILL'), 5000);
    try {
      const [exit, signal] = await ended;
      if (process.platform !== 'win32') {
        assert.equal(signal, null);
        assert.equal(exit, 0, trace);
      }
    } finally { clearTimeout(timer); }
  }
  const rows = readFileSync(frames, 'utf8').trim().split('\n').map(line => JSON.parse(line));
  assert.ok(rows.some(row => row.mark === 'scripts ran'));
  assert.ok(rows.some(row => row.commands > 0 && row.present > 0));
  return { renderer: 'native', window: 'cpu', scriptsRan: true, presented: true, confirmed: true, phase: json(app.state).phase };
}

try {
  const { releases, template, key } = build();
  const browser = await chromium.launch();
  const report = { platform: process.platform, arch: process.arch, version: json(join(pkg,'package.json')).version,
    cli: digest(cli), shell: digest(shell), chromium: browser.version(), trials: [] };
  try {
    for (const mode of ['served-only','read-failure','host-failure','missing-failure','healthy','ordinary']) {
      report.trials.push(await trial(browser, mode, releases));
    }
    if (process.env.KRATE_PILOT_FEED === '1') {
      const { rehearse } = await import('./native-pilot-feed.mjs');
      report.feed = await rehearse({ project, fresh, cli, shell, template, key, session, environment, browser, saved, digest });
      if (mac) assert.equal(report.feed.installed, digest(releases['1.1.0']));
    }
  } finally { await browser.close(); }
  report.binaries = Object.fromEntries(Object.entries(releases).map(([version, file]) => [version, digest(file)]));
  if (process.env.KRATE_NATIVE_GUI === '1') report.native = await nativeWindow(releases);
  console.log(JSON.stringify(report, null, 2));
} finally {
  rmSync(fresh,{recursive:true,force:true});
}
