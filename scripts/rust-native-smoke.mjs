#!/usr/bin/env node
/**
 * Creates, builds, develops and tests a desktop app with the Rust commands,
 * the way a project on this platform would.
 *
 *   node scripts/rust-native-smoke.mjs target/debug/krate-rs [target/debug/krate-shell]
 *
 * The shell is the one next to krate when it is not given. The path of the app
 * has a space, a non-ASCII letter, "#" and "%". With the go command the app has
 * Go host code too. KRATE_NATIVE_GUI=1 also runs the app's own test, which
 * opens a window. Needs built packages/runtime and packages/app. Every check
 * runs, and all failures are listed at the end. KRATE_SMOKE_KEEP=1 keeps the
 * app.
 */
import { spawn, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..');
const krate = resolve(process.argv[2] || '');
if (!process.argv[2] || !existsSync(krate)) {
  console.error('usage: rust-native-smoke.mjs <krate binary> [krate-shell binary]');
  process.exit(2);
}
const windows = process.platform === 'win32';
const env = { ...process.env, NO_COLOR: '1' };
if (process.argv[3]) env.KRATE_SHELL = resolve(process.argv[3]);
const failures = [];
const check = (ok, what, detail = '') => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures.push(`${what}${detail ? `\n${String(detail).slice(-3000)}` : ''}`);
  return ok;
};
const run = (program, args, cwd) => {
  const r = spawnSync(program, args, { cwd, env, encoding: 'utf8', timeout: 300_000 });
  return { ok: r.status === 0, out: `${r.stdout ?? ''}${r.stderr ?? ''}${r.error ?? ''}` };
};

const go = spawnSync('go', ['version']).status === 0;
const top = mkdtempSync(join(realpathSync.native(tmpdir()), 'krate nativé #1 50% '));
const app = join(top, 'my app');
const file = (path) => join(app, ...path.split('/'));
const read = (path) => readFileSync(file(path), 'utf8');
const edit = (path, from, to) => {
  const text = read(path);
  if (!text.includes(from)) throw new Error(`${path} has no ${from}`);
  writeFileSync(file(path), text.replace(from, to));
};

function create() {
  const made = run(krate, ['native', 'init', app, ...(go ? ['--go'] : [])], top);
  if (!check(made.ok, `init${go ? ' --go' : ''}`, made.out)) return false;
  mkdirSync(file('node_modules/@krate'), { recursive: true });
  for (const name of ['app', 'core', 'runtime']) {
    symlinkSync(join(repo, 'packages', name), file(`node_modules/@krate/${name}`), windows ? 'junction' : 'dir');
  }
  if (go) {
    const native = join(repo, 'packages', 'native').replaceAll('\\', '/');
    const module = 'github.com/kratejs/krate/packages/native';
    writeFileSync(file('go.mod'), `module my-app\n\ngo 1.26.1\n\nrequire ${module} v0.0.0\n\nreplace ${module} => ${JSON.stringify(native)}\n`);
    const tidy = run('go', ['mod', 'tidy'], app);
    check(tidy.ok, 'go mod tidy', tidy.out);
  }
  // Another page, which a link reaches without loading the app again.
  writeFileSync(file('src/pages/about.tsx'), 'export default function About() {\n  return <main><h2>About</h2></main>;\n}\n');
  edit('src/pages/index.tsx', '</main>', '<a id="about" href="/about">About</a></main>');
  mkdirSync(file('tests'));
  writeFileSync(file('tests/app.native.test.ts'), `import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { launch, type App } from '@krate/app/driver';
let app: App;
before(async () => { app = await launch(); });
after(async () => { await app?.close(); });
test('a button calls the host', async () => {
  const page = app.page();
  await page.waitFor('button');
  await page.click('button');
  await page.waitFor(() => document.querySelector('p')?.textContent?.includes('Hello, world'));
  assert.deepEqual(await page.errors(), []);
});
${go ? `test('a button calls Go', async () => {
  const page = app.page();
  await page.evaluate(() => (document.querySelectorAll('button')[1] as HTMLElement).click());
  await page.waitFor(() => document.body.textContent?.includes('Tasks: 1') && document.querySelector('li')?.textContent?.startsWith('Task 1'));
});
` : ''}test('a link swaps the page in', async () => {
  const page = app.page();
  await page.evaluate(() => {
    (globalThis as any).kept = 1;
    (document.querySelector('#about') as HTMLElement).click();
  });
  await page.waitFor(() => location.pathname.startsWith('/about') && document.querySelector('h2')?.textContent === 'About');
  assert.equal(await page.evaluate(() => (globalThis as any).kept), 1);
});
`);
  return true;
}

function build() {
  const built = run(krate, ['native', 'build', app], top);
  if (!check(built.ok, 'build', built.out)) return;
  const manifest = JSON.parse(read('dist-native/app/app.json'));
  check(manifest.strictPermissions && manifest.productName === 'My App', 'app.json', JSON.stringify(manifest));
  check(existsSync(file('dist-native/app/dist/index.html')) && existsSync(file('dist-native/app/host/host.js')), 'the UI and the host bundle');
  check(!read('dist-native/app/dist/index.html').includes('This ran in the host'), 'no host code in the page');
  // A signal of the host is followed, and not read once.
  if (go) {
    const scripts = readdirSync(file('dist-native/app/dist/assets')).filter((n) => n.endsWith('.js'));
    const code = scripts.map((n) => read(`dist-native/app/dist/assets/${n}`)).join('\n');
    check(/[`'"]Tasks: [`'"],/.test(code) && !/[`'"]Tasks: [`'"],\s*[\w$]+\(\)/.test(code), 'a page that follows a signal', /.{80}Tasks: .{60}/s.exec(code)?.[0]);
  }
  if (go) check(existsSync(file(`dist-native/app/${manifest.gohost.binary}`)), 'the Go host');
  check(/run it with: dist-native[\\/]/.test(built.out), 'a program to start', built.out);
}

/** Reads the news of the build from the shell's frames. */
async function follow(url, headers, news) {
  const decoder = new TextDecoder();
  const answer = await fetch(url, { headers });
  for await (const chunk of answer.body) {
    for (const m of decoder.decode(chunk).matchAll(/"type":"([a-z-]+)"/g)) news.push(m[1]);
  }
}

async function develop() {
  const dev = spawn(krate, ['native', 'dev', app, '--browser'], { cwd: top, env });
  let out = '';
  for (const s of [dev.stdout, dev.stderr]) s.setEncoding('utf8').on('data', (d) => (out += d));
  const exited = new Promise((done) => dev.on('exit', done));
  const until = async (done, seconds) => {
    for (let n = 0; n < seconds * 20; n++) {
      if (await done()) return true;
      if (dev.exitCode !== null) return false;
      await sleep(50);
    }
    return false;
  };
  try {
    const url = () => /http:\/\/127\.0\.0\.1:\d+\/\S+/.exec(out)?.[0];
    if (!check(await until(url, 240), 'dev --browser', out)) return;
    const first = await fetch(url(), { redirect: 'manual' });
    const cookie = first.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ');
    const origin = new URL(url()).origin;
    const headers = { cookie, accept: 'text/html' };
    const page = async () => (await fetch(`${origin}/`, { headers })).text();
    const html = await page();
    check(html.includes('<h1>My App</h1>'), 'a page of the dev server', html);
    const frames = /"frames":"([^"]*)"/.exec(html)?.[1];
    if (!check(frames, 'the address of the news', html)) return;
    const news = [];
    const following = follow(origin + frames, headers, news).catch(() => {});
    check(await until(() => news.includes('connected'), 10), 'the news of the build', news.join(', '));
    const step = async (what, change, done) => {
      news.length = 0;
      change();
      check(await until(done, 90), what, `${news.join(', ')}\n${out}`);
    };
    const index = 'src/pages/index.tsx';
    await step('an edit of the page', () => edit(index, '>Greet<', '>Greet me<'), () => news.includes('reload'));
    check((await page()).includes('Greet me'), 'the page after an edit');
    await step(
      'an edit of host code',
      () => edit('src/lib/greet.host.ts', 'ran in the host', 'runs in the host'),
      () => out.includes('host code') && read('.krate/native/dev/app/host/host.js').includes('runs in the host'),
    );
    if (go) {
      out = '';
      const [from, to] = ['Title: title}', 'Title: title + "!"}'];
      await step('an edit of Go code', () => edit('src/lib/tasks.go', from, to), () => /Go host.*restarted/.test(out));
    }
    await step('an error of host code', () => edit(index, '{ greet }', '{ greet, gone }'), () => news.includes('build-error'));
    await step('its repair', () => edit(index, '{ greet, gone }', '{ greet }'), () => news.includes('reload'));
    void following;
  } finally {
    // Windows has no signal that asks a process to end.
    if (windows) spawnSync('taskkill', ['/pid', String(dev.pid), '/t', '/f']);
    else dev.kill('SIGINT');
    const code = await Promise.race([exited, sleep(15_000, 'running')]);
    if (!windows) check(code === 0, 'dev ends at Ctrl+C', `${code}\n${out}`);
    if (code === 'running') dev.kill('SIGKILL');
  }
}

/** One call of a host function, in the frames of the client. */
async function call(origin, cookie, fn, args) {
  const json = Buffer.from(JSON.stringify({ calls: [{ id: 1, fn, args }] }));
  const body = Buffer.alloc(json.length + 6);
  body.writeUInt32BE(json.length);
  json.copy(body, 4);
  const headers = { cookie, origin, 'content-type': 'application/x-krate-frames' };
  return (await fetch(`${origin}/__krate/call`, { method: 'POST', headers, body })).text();
}

/** One file with everything, moved to where nothing of the project is. */
async function release() {
  const built = run(krate, ['native', 'build', app, '--release'], top);
  if (!check(built.ok, 'build --release', built.out)) return;
  const report = JSON.parse(read('dist-native/report.json'));
  const [target] = report.targets;
  if (!check(report.layout === 'executable' && target?.size > 1e6 && !target.host, 'report.json', JSON.stringify(report))) return;
  const program = join(top, `release é${windows ? '.exe' : ''}`);
  copyFileSync(file(`dist-native/${target.binary}`), program);
  if (process.platform === 'darwin') {
    const signed = run('codesign', ['--verify', '--strict', program], top);
    check(signed.ok, 'the signature of the linker', signed.out);
  }
  const version = run(program, ['--version'], top);
  check(version.out.trim() === 'My App 0.1.0', '--version of the app', version.out);
  await starts(program, 'one file');
}

/** Starts an app in browser mode, reads a page and calls its Go host. */
async function starts(program, what) {
  const started = spawn(program, ['--browser'], { cwd: top, env });
  let out = '';
  started.on('error', (e) => (out += e));
  for (const s of [started.stdout, started.stderr]) s.setEncoding('utf8').on('data', (d) => (out += d));
  try {
    const url = () => /url (http:\S+)/.exec(out)?.[1];
    for (let n = 0; n < 600 && !(url() && /^ready$/m.test(out)) && started.exitCode === null; n++) await sleep(50);
    if (!check(url(), `${what}: it starts`, out)) return;
    const first = await fetch(url(), { redirect: 'manual' });
    const cookie = first.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ');
    const { origin } = new URL(url());
    const html = await (await fetch(`${origin}/`, { headers: { cookie, accept: 'text/html' } })).text();
    check(html.includes('<h1>My App</h1>'), `${what}: a page`, html);
    const { gohost } = JSON.parse(read('.krate/native/release/stage/app/app.json'));
    if (go) {
      const fn = gohost.funcs.find((f) => f.endsWith('.Add'));
      const answer = await call(origin, cookie, fn, ['from a release']);
      check(answer.includes('from a release'), `${what}: a call of the Go host`, `${fn}: ${answer}\n${out}`);
    }
  } finally {
    started.kill();
    await Promise.race([new Promise((done) => started.on('exit', done)), sleep(5000)]);
  }
}

/** The packages of this system, and one of them installed as people do it. */
async function install() {
  const formats = { linux: 'deb,rpm', darwin: 'dmg,pkg', win32: 'nsis' }[process.platform];
  const made = run(krate, ['native', 'package', app, '--format', formats], top);
  if (!check(made.ok, `package --format ${formats}`, made.out)) return;
  const packages = file('dist-native/packages');
  const find = (ending) => join(packages, readdirSync(packages).find((n) => n.endsWith(ending)) ?? `no ${ending}`);
  if (process.platform === 'linux') {
    const put = run('sudo', ['-n', 'dpkg', '-i', find('.deb')], top);
    if (check(put.ok, 'dpkg installs the .deb', put.out)) await starts('/usr/bin/my-app', 'the installed app');
    const gone = run('sudo', ['-n', 'dpkg', '-r', 'my-app'], top);
    check(gone.ok && !existsSync('/usr/bin/my-app') && !existsSync('/usr/lib/my-app'), 'dpkg removes it', gone.out);
  } else if (process.platform === 'darwin') {
    const at = join(top, 'mounted');
    const mount = run('hdiutil', ['attach', '-nobrowse', '-readonly', '-mountpoint', at, find('.dmg')], top);
    if (!check(mount.ok, 'the .dmg opens', mount.out)) return;
    const to = join(top, 'Applications');
    const copy = run('ditto', [join(at, 'My App.app'), join(to, 'My App.app')], top);
    check(copy.ok && existsSync(join(at, 'Applications')), 'it has the app and a link to Applications', copy.out);
    run('hdiutil', ['detach', '-force', at], top);
    await starts(join(to, 'My App.app/Contents/MacOS/My App'), 'the app of the .dmg');
  } else {
    const put = run(find('-setup.exe'), ['/S'], top);
    const dir = join(process.env.ProgramFiles, 'My App');
    if (!check(put.ok && existsSync(join(dir, 'My App.exe')), 'the installer installs silently', put.out)) return;
    await starts(join(dir, 'My App.exe'), 'the installed app');
    // It runs a copy of itself, which goes on after it has ended.
    run(join(dir, 'Uninstall.exe'), ['/S'], top);
    for (let n = 0; n < 200 && existsSync(dir); n++) await sleep(100);
    check(!existsSync(dir), 'the uninstaller removes it');
  }
}

function test() {
  const tested = run(krate, ['native', 'test', app], top);
  check(tested.ok, 'test in a real window', tested.out);
}

try {
  if (create()) {
    build();
    await release();
    if (process.env.KRATE_NATIVE_INSTALL === '1') await install();
    await develop();
    if (process.env.KRATE_NATIVE_GUI === '1') test();
  }
} finally {
  if (process.env.KRATE_SMOKE_KEEP === '1') console.log(`kept ${app}`);
  else rmSync(top, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
if (failures.length) {
  console.error(`\n${failures.length} failed:\n${failures.join('\n\n')}`);
  process.exit(1);
}
console.log('all native checks passed');
