// Run with a built platform package on a desktop, for example:
// node scripts/native-runtime.mjs dist-platform/core-darwin-arm64 packages
// The app drives itself. All files, even its home directory, are temporary.
import assert from 'node:assert/strict';
import { execFile, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { nativeShell } from './platform-package.mjs';

const root = resolve(import.meta.dirname, '..');
assert.ok(process.argv[2], 'usage: node scripts/native-runtime.mjs <platform-package> [packages]');
const pkg = resolve(process.argv[2]);
const packages = resolve(process.argv[3] || join(root, 'packages'));
const fixture = join(root, 'crates/krate-native/tests/it/data/webless');
const ext = process.platform === 'win32' ? '.exe' : '';
const binary = name => join(pkg, 'bin', name + ext);
const read = path => readFileSync(path, 'utf8');
const json = path => JSON.parse(read(path));
const hash = path => createHash('sha256').update(readFileSync(path)).digest('hex');
const appId = 'org.krate.sales';
const version = json(join(pkg, 'package.json')).version;
const temp = mkdtempSync(join(tmpdir(), 'krate-runtime-'));
const app = join(temp, 'project');
const home = join(temp, 'home');
const env = {
  ...process.env, HOME: home, APPDATA: home, LOCALAPPDATA: home,
  TMPDIR: temp, TEMP: temp, TMP: temp, XDG_RUNTIME_DIR: temp,
  XDG_DATA_HOME: home, XDG_CACHE_HOME: home, XDG_CONFIG_HOME: home, XDG_STATE_HOME: home,
  KRATE_RENDERER_TRACE: '1', KRATE_SHELL: binary(nativeShell),
};
const opts = { cwd: temp, env, encoding: 'utf8', timeout: 120_000, killSignal: 'SIGKILL' };
const data = join(home, process.platform === 'darwin' ? 'Library/Application Support' : '', appId);
const outside = join(temp, 'ungranted.txt');
const other = join(temp, 'foreign');
const out = join(app, 'dist-native');
const name = 'Krate Sales';
const expected = name + ' 1.0.0';

function build(...flags) {
  const args = ['native', 'build', '.', '--renderer', 'native', '--window', 'cpu', ...flags];
  const run = spawnSync(binary('krate'), args, { ...opts, cwd: app });
  if (run.error) throw run.error;
  return { status: run.status, log: run.stdout + run.stderr };
}

function prepare(blocked) {
  for (const dir of [home, other, join(app, 'src/pages'), join(app, 'public'), join(app, 'node_modules/local-plot')]) {
    mkdirSync(dir, { recursive: true });
  }
  for (const part of ['app', 'runtime']) {
    const source = join(packages, part);
    const dest = join(app, 'node_modules/@krate', part);
    cpSync(join(source, 'dist'), join(dest, 'dist'), { recursive: true });
    copyFileSync(join(source, 'package.json'), join(dest, 'package.json'));
  }
  writeFileSync(join(other, 'app.json'), JSON.stringify({ appId: 'org.krate.other', productName: 'Other', debug: true }));
  writeFileSync(outside, 'untouched');
  writeFileSync(join(app, 'package.json'), JSON.stringify({ name: 'sales', type: 'module', private: true }));
  writeFileSync(join(app, 'krate.config.ts'), 'export default ' + JSON.stringify({
    entry: 'src/pages/index.tsx', pagesDir: 'src/pages', outDir: 'dist',
    native: {
      appId, productName: name, version: '1.0.0',
      window: { width: 450, height: 320 },
      permissions: ['app', 'fs', 'window', 'page'],
    },
  }));
  const copy = (from, to) => copyFileSync(join(fixture, from), join(app, to));
  copy('print.tsx', 'src/pages/index.tsx');
  const denied = build('--release');
  assert.equal(denied.status, 1, denied.log);
  assert.match(denied.log, /KR7320/);
  assert.ok(!existsSync(join(out, 'report.json')));
  for (const part of ['src', 'public']) cpSync(join(fixture, part), join(app, part), { recursive: true });
  copy('dependency.js', 'node_modules/local-plot/index.js');
  writeFileSync(join(app, 'node_modules/local-plot/package.json'), JSON.stringify({ name: 'local-plot', type: 'module', main: 'index.js' }));
  writeFileSync(join(app, 'src/input.ts'), 'export const ungranted = ' + JSON.stringify(outside) + ', blocked = ' + JSON.stringify(blocked) + ';');
  const adjacent = build('--out', 'adjacent');
  assert.equal(adjacent.status, 0, adjacent.log);
  const os = process.platform === 'win32' ? 'windows' : process.platform;
  const arch = process.arch === 'x64' ? 'amd64' : process.arch;
  const directory = join(app, 'adjacent', os + '-' + arch);
  const manifest = json(join(directory, 'app/app.json'));
  assert.equal(manifest.debug, false);
  assert.equal(manifest.strictPermissions, true);
  assert.equal(manifest.renderer, 'native');
  assert.equal(manifest.rendererWindow, 'cpu');
  const built = build('--release');
  assert.equal(built.status, 0, built.log);
  assert.match(built.log, /KR7321/);
  assert.doesNotMatch(built.log, /KR7320/);
  const report = json(join(out, 'report.json'));
  assert.equal(report.layout, 'executable');
  const program = join(temp, 'Sales' + ext);
  copyFileSync(join(out, report.targets[0].binary), program);
  const diagnostics = [denied.log, built.log].map(log => log.split('\n').filter(line => /KR732[01]|index\.tsx:2|chart\.ts:2/.test(line)));
  return { program, adjacentProgram: join(directory, name + ext), diagnostics };
}

function launchChecks(program, embedded) {
  const run = (...args) => {
    const check = spawnSync(program, ['--version', ...args], opts);
    if (check.error) throw check.error;
    return check;
  };
  const dev = run('--dev');
  assert.equal(dev.status, 2, dev.stderr);
  assert.match(dev.stderr, /--dev is not available in a distributed app/);
  const pages = run('--pages', 'http://127.0.0.1:3000/');
  assert.equal(pages.status, 2, pages.stderr);
  assert.match(pages.stderr, /--pages needs --dev/);
  const foreign = run(other);
  const own = run();
  assert.equal(own.status, 0, own.stderr);
  assert.equal(own.stdout.trim(), expected);
  if (embedded) {
    // A one-file app ignores the argument and runs only the app inside.
    assert.equal(foreign.status, 0, foreign.stderr);
    assert.equal(foreign.stdout.trim(), expected);
  } else {
    assert.equal(foreign.status, 2, foreign.stderr);
    assert.match(foreign.stderr, /not another app directory/);
    assert.equal(foreign.stdout, '');
  }
  assert.ok(!existsSync(data));
  return { dev: dev.status, pages: pages.status, foreign: foreign.status, product: own.stdout.trim() };
}

async function launch(program, blocked) {
  // A production app never starts the command channel. Send a harmless command
  // and inspect its entire output after the permitted page calls quit.
  const { stdout, stderr } = await new Promise((resolve, reject) => {
    const child = execFile(program, [], opts, (error, stdout, stderr) => {
      if (error) reject(new Error(String(error) + '\n' + stdout + stderr));
      else resolve({ stdout, stderr });
    });
    child.stdin.end('views\n');
  });
  assert.equal(stdout.trim(), 'ready', stdout + stderr);
  assert.match(stderr, /renderer=native window=cpu/);
  assert.ok(stderr.includes('blocked navigation to "' + blocked + '"'), stderr);
  const result = json(join(data, 'result.json'));
  const denied = data => ({ code: 'permission_denied', data });
  assert.equal(result.error, undefined, JSON.stringify(result));
  assert.deepEqual(result.outside, new Array(2).fill(denied({ permission: 'fs', reason: 'outside_scope', path: outside })));
  assert.equal(read(outside), 'untouched');
  const route = '/log?__krate_win=log';
  assert.deepEqual(result.log, { from: 'log', data: {
    before: route, after: route, text: 'Log',
    denied: [denied({ permission: 'fs:read' }), denied({ permission: 'fs' })],
  } });
  assert.equal(result.before, name);
  assert.equal(result.after, result.before);
  assert.equal(read(join(data, 'note.txt')), 'original');
  assert.equal(result.note, 'original');
  assert.equal(result.saved, 'report.txt');
  assert.equal(result.displayed, 'Sales by month / Table / Sales: 12', JSON.stringify(result));
  assert.equal(result.reopened, result.displayed);
  assert.equal(read(join(data, result.saved)), result.displayed);
  assert.ok(!existsSync(join(data, 'report.pdf')));
  return { stdout, stderr, result, ungranted: read(outside) };
}

let connections = 0;
const local = createServer(socket => {
  connections++;
  socket.destroy();
});
try {
  local.listen(0, '127.0.0.1');
  await once(local, 'listening');
  const blocked = 'http://127.0.0.1:' + local.address().port + '/blocked';
  const { program, adjacentProgram, diagnostics } = prepare(blocked);
  assert.equal(hash(adjacentProgram), hash(binary(nativeShell)));
  const checks = { directory: launchChecks(adjacentProgram, false), embedded: launchChecks(program, true) };
  const session = await launch(program, blocked);
  assert.equal(connections, 0);
  console.log(JSON.stringify({
    version, platform: process.platform, arch: process.arch, diagnostics, checks,
    hashes: { compiler: hash(binary('krate')), shell: hash(adjacentProgram), app: hash(program) },
    ...session, connections,
  }, null, 2).replaceAll(JSON.stringify(temp).slice(1, -1), '<temp>'));
} finally {
  local.close();
  rmSync(temp, { recursive: true, force: true });
}
