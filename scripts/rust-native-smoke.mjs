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
 * runs, and all failures are listed at the end. KRATE_SMOKE_ONLY=update,dev
 * leaves out the others of build, release, install, sign, update, measure, dev and test. KRATE_SMOKE_KEEP=1 keeps the
 * app.
 */
import { spawn, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { gpgKey, macIdentity, signtool, windowsCertificate } from './rust-native-sign.mjs';
import { removeDir } from './smoke-cleanup.mjs';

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
// Far more than anything here takes: it only ends a check that is broken.
const PATIENCE = 180;
/** Asks every 50 ms until something is there, `gone` says that it never will be, or the time is over. */
const waitFor = async (done, gone = () => false, seconds = PATIENCE) => {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(50)) {
    if (await done()) return true;
    if (gone()) return Boolean(await done());
  }
  return false;
};
const check = (ok, what, detail = '') => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures.push(`${what}${detail ? `\n${String(detail).slice(-3000)}` : ''}`);
  return ok;
};
const run = (program, args, cwd, more = {}) => {
  const r = spawnSync(program, args, { cwd, env: { ...env, ...more }, encoding: 'utf8', timeout: 1_200_000 });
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
before(async () => { app = await launch({ timeout: 60_000 }); });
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
  check(/run it with: (?:& )?'[^\r\n]*[\\/]dist-native[\\/][^\r\n]*[\\/]My App(?:\.exe)?'/.test(built.out), 'a program to start', built.out);
}

/** Reads the news of the build from the shell's frames. */
async function follow(url, headers, news) {
  // The frames have bytes that are no text, and a chunk may end inside a word.
  let text = '';
  const answer = await fetch(url, { headers });
  for await (const chunk of answer.body) {
    text += Buffer.from(chunk).toString('latin1');
    let end = 0;
    for (const m of text.matchAll(/"type":"([a-z-]+)"/g)) {
      news.push(m[1]);
      end = m.index + m[0].length;
    }
    text = text.slice(end).slice(-64);
  }
}

async function develop() {
  const dev = spawn(krate, ['native', 'dev', app, '--browser'], { cwd: top, env });
  let out = '';
  for (const s of [dev.stdout, dev.stderr]) s.setEncoding('utf8').on('data', (d) => (out += d));
  const exited = new Promise((done) => dev.on('exit', done));
  const until = (done, seconds) => waitFor(done, () => dev.exitCode !== null, seconds);
  try {
    const url = () => /http:\/\/127\.0\.0\.1:\d+\/\S+/.exec(out)?.[0];
    if (!check(await until(url, 600), 'dev --browser', out)) return;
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
    check(await until(() => news.includes('connected')), 'the news of the build', news.join(', '));
    const step = async (what, change, done) => {
      news.length = 0;
      change();
      check(await until(done), what, `${news.join(', ')}\n${out}`);
    };
    const index = 'src/pages/index.tsx';
    // A tab loads the page when it is told to: then the edit has to be there.
    // The watcher may also tell of files from before the edit.
    let after = '';
    await step('an edit of the page', () => edit(index, '>Greet<', '>Greet me<'), async () => {
      if (!news.includes('reload')) return false;
      news.length = 0;
      after = await page();
      return after.includes('Greet me');
    });
    check(after.includes('Greet me'), 'the page after an edit', after);
    await step(
      'an edit of host code',
      () => edit('src/lib/greet.host.ts', 'ran in the host', 'runs in the host'),
      () => {
        try {
          return out.includes('host code') && read('.krate/native/dev/app/host/host.js').includes('runs in the host');
        } catch {
          return false; // It is being replaced.
        }
      },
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
    const code = await Promise.race([exited, sleep(60_000, 'running')]);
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
  // Macs with Intel run programs without a signature, and those have none.
  const linkerSigns = process.platform === 'darwin' && process.arch === 'arm64';
  if (linkerSigns) {
    const signed = run('codesign', ['--verify', '--strict', program], top);
    check(signed.ok, 'the signature of the linker', signed.out);
  }
  const version = run(program, ['--version'], top);
  check(version.out.trim() === 'My App 0.1.0', '--version of the app', version.out);
  await starts(program, 'one file');
}

/** Starts an app in browser mode, gives it to `use` and ends it, at once. */
async function running(program, what, more, use, args = ['--browser']) {
  const started = spawn(program, args, { cwd: top, env: { ...env, ...more } });
  let out = '';
  started.on('error', (e) => (out += e));
  for (const s of [started.stdout, started.stderr]) s.setEncoding('utf8').on('data', (d) => (out += d));
  try {
    const url = () => /url (http:\S+)/.exec(out)?.[1];
    await waitFor(() => url() && /^ready$/m.test(out), () => started.exitCode !== null);
    if (!check(url(), `${what}: it starts`, out)) return;
    const first = await fetch(url(), { redirect: 'manual' });
    const cookie = first.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ');
    await use(new URL(url()).origin, cookie, () => out);
  } finally {
    const ended = started.exitCode !== null || new Promise((done) => started.on('exit', done));
    started.kill('SIGKILL');
    await Promise.race([ended, sleep(60_000)]);
  }
}

/** Starts an app, reads a page and calls its Go host. */
async function starts(program, what) {
  await running(program, what, {}, async (origin, cookie, out) => {
    const html = await (await fetch(`${origin}/`, { headers: { cookie, accept: 'text/html' } })).text();
    check(html.includes('<h1>My App</h1>'), `${what}: a page`, html);
    const { gohost } = JSON.parse(read('.krate/native/release/stage/app/app.json'));
    if (go) {
      const fn = gohost.funcs.find((f) => f.endsWith('.Add'));
      const answer = await call(origin, cookie, fn, ['from a release']);
      check(answer.includes('from a release'), `${what}: a call of the Go host`, `${fn}: ${answer}\n${out()}`);
    }
  });
}

/** Signs the packages with a certificate of this job, and has the system look. */
async function sign() {
  const packages = file('dist-native/packages');
  const find = (ending) => readdirSync(packages).filter((n) => n.endsWith(ending)).map((n) => join(packages, n));
  const krateNative = (what, args, more) => {
    const done = run(krate, ['native', ...args], top, more);
    return check(done.ok, what, done.out);
  };
  const dir = join(top, 'keys');
  mkdirSync(dir);
  // One byte in the middle of a copy is another one.
  const spoiled = (path) => {
    const copy = join(dir, `spoiled-${path.split(/[\\/]/).pop()}`);
    const data = readFileSync(path);
    data[data.length >> 1] ^= 0xFF;
    writeFileSync(copy, data);
    return copy;
  };
  if (process.platform === 'linux') {
    const key = gpgKey(run, dir);
    if (!krateNative('sign --gpg-key', ['sign', app, '--gpg-key', key.id], key.env)) return;
    const signed = find('.asc');
    check(signed.length >= 3, 'a signature beside each package', signed.join(', '));
    const right = (signature, path) => run('gpg', ['--batch', '--verify', signature, path], top, key.env);
    for (const s of signed) {
      const seen = right(s, s.slice(0, -4));
      check(seen.ok, `gpg --verify ${s.split('/').pop()}`, seen.out);
    }
    check(!right(signed[0], spoiled(signed[0].slice(0, -4))).ok, 'gpg refuses a package that was changed');
  } else if (process.platform === 'darwin') {
    const identity = macIdentity(run, dir);
    try {
      const bundle = join(packages, `darwin-${process.arch === 'arm64' ? 'arm64' : 'amd64'}`, 'My App.app');
      const right = () => run('codesign', ['--verify', '--deep', '--strict', '--verbose=2', bundle], top);
      if (!krateNative('sign --identity', ['sign', app, '--identity', identity.id, '--timestamp-url', 'none', '--format', 'dmg'])) return;
      check(right().ok, 'codesign --verify', right().out);
      const info = run('codesign', ['-dvv', bundle], top).out;
      check(/runtime/.test(info) && info.includes('Krate CI Signing'), 'the identity and the hardened runtime', info);
      const image = run('codesign', ['--verify', '--strict', find('.dmg')[0]], top);
      check(image.ok, 'the signature of the .dmg', image.out);
      await starts(join(bundle, 'Contents/MacOS/My App'), 'the signed app');
      const page = join(bundle, 'Contents/Resources/icon.icns');
      copyFileSync(spoiled(page), page);
      check(!right().ok, 'codesign refuses a bundle that was changed');
    } finally {
      identity.end();
    }
    await store();
  } else {
    const more = windowsCertificate(run, dir, 'CN=Krate CI');
    const tool = signtool();
    if (!check(tool, 'signtool of the SDK')) return;
    const config = read('krate.config.ts');
    edit('krate.config.ts', 'native: {', "native: { bundle: { windows: { publisher: 'CN=Krate CI' } },");
    const made = krateNative('package --sign', ['package', app, '--sign', '--format', 'nsis,msix'], more);
    writeFileSync(file('krate.config.ts'), config);
    if (!made) return;
    const right = (path) => run(tool, ['verify', '/pa', path], top);
    const program = join(packages, `windows-${process.arch === 'arm64' ? 'arm64' : 'amd64'}`, 'My App', 'My App.exe');
    const [msix] = find('.msix');
    for (const path of [program, ...find('-setup.exe'), msix]) {
      const seen = right(path);
      check(seen.ok, `signtool verify ${path.split('\\').pop()}`, seen.out);
    }
    check(!right(spoiled(program)).ok, 'signtool refuses a program that was changed');
    await starts(program, 'the signed app');
    const shell = (script) => run('powershell', ['-NoProfile', '-NonInteractive', '-Command', script], top);
    const put = shell(`$ErrorActionPreference = 'Stop'; Add-AppxPackage -Path '${msix.replaceAll("'", "''")}'; (Get-AppxPackage | Where-Object Publisher -eq 'CN=Krate CI').PackageFullName`);
    if (check(put.ok && /_\d+\.\d+\.\d+\.0_/.test(put.out), 'Windows installs the .msix', put.out)) {
      const gone = shell("Get-AppxPackage | Where-Object Publisher -eq 'CN=Krate CI' | Remove-AppxPackage");
      check(gone.ok, 'and removes it', gone.out);
    }
  }
}

/** The app for the Mac App Store, signed for this machine only. */
async function store() {
  const made = run(krate, ['native', 'package', app, '--target', 'mas'], top);
  if (!check(made.ok, 'package --target mas', made.out)) return;
  const packages = file('dist-native/packages');
  const stage = readdirSync(packages).find((n) => n.startsWith('mas-'));
  const bundle = join(packages, stage, 'My App.app');
  const rights = run('codesign', ['-d', '--entitlements', '-', bundle], top).out;
  check(rights.includes('com.apple.security.app-sandbox') && readdirSync(packages).some((n) => n.endsWith('-mas.pkg')), 'an app with a sandbox and its .pkg', rights);
  // The sandbox does not let it listen, so it shows its window.
  const shown = spawn(join(bundle, 'Contents/MacOS/My App'), [], { cwd: top, env });
  let out = '';
  for (const s of [shown.stdout, shown.stderr]) s.setEncoding('utf8').on('data', (d) => (out += d));
  await sleep(8000);
  check(shown.exitCode === null && shown.signalCode === null, 'the app runs in the sandbox', out);
  shown.kill('SIGKILL');
}

/**
 * An installed app updates itself with a patch, over a server here. The new
 * version ends before it has shown that it runs, and the old one comes back.
 */
async function update() {
  const hosted = join(top, 'hosted');
  const old = join(top, 'old');
  for (const dir of [hosted, old]) mkdirSync(dir);
  const asked = [];
  const server = createServer((q, r) => {
    const name = decodeURIComponent(q.url.slice(1));
    asked.push(name);
    const there = existsSync(join(hosted, name));
    r.writeHead(there ? 200 : 404).end(there ? readFileSync(join(hosted, name)) : '');
  });
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  const url = `http://127.0.0.1:${server.address().port}`;
  const config = read('krate.config.ts');
  const about = read('src/pages/about.tsx');
  try {
    const key = join(top, 'updater.key');
    const made = run(krate, ['native', 'keygen', '--key-out', key], top);
    const publicKey = /publicKey: "([^"]+)"/.exec(made.out)?.[1];
    if (!check(made.ok && publicKey, 'keygen', made.out)) return;
    const keys = { KRATE_UPDATER_PRIVATE_KEY_FILE: key };
    const updater = `debug: true, updater: { url: 'https://acme.example/latest-{target}.json', publicKey: '${publicKey}' },`;
    edit('krate.config.ts', 'native: {', `native: { ${updater}`);
    writeFileSync(file('src/pages/about.tsx'), "import { check } from '@krate/app/updater';\nexport default function About() {\n  return <main><button onClick={() => check()}>Update</button></main>;\n}\n");
    const packages = file('dist-native/packages');
    const format = process.platform === 'linux' ? 'tar.gz' : 'zip';
    const release = (what, ...more) => {
      rmSync(packages, { recursive: true, force: true });
      const built = run(krate, ['native', 'build', app, '--release', '--package', '--format', format, ...more], top, keys);
      if (!check(built.ok, what, built.out)) return;
      return readdirSync(packages).find((n) => n.endsWith(format));
    };
    const first = release('a release with a feed');
    if (!first) return;
    copyFileSync(join(packages, first), join(old, first));
    const to = join(top, 'installed');
    mkdirSync(to);
    const [tool, args] = {
      linux: ['tar', ['-xzf', join(old, first), '-C', to]],
      darwin: ['ditto', ['-x', '-k', join(old, first), to]],
      win32: [join(process.env.SystemRoot ?? '', 'System32', 'tar.exe'), ['-xf', join(old, first), '-C', to]],
    }[process.platform];
    const unpacked = run(tool, args, top);
    if (!check(unpacked.ok, 'it unpacks', unpacked.out)) return;
    const program = join(to, { linux: 'my-app', darwin: 'My App.app/Contents/MacOS/My App', win32: 'My App/My App.exe' }[process.platform]);

    edit('krate.config.ts', "version: '0.1.0'", "version: '0.2.0'");
    if (!release('the next release, with a patch', '--delta-from', old, '--update-base-url', url)) return;
    for (const name of readdirSync(packages).filter((n) => /\.(json|krpatch|zip|gz)$/.test(n))) copyFileSync(join(packages, name), join(hosted, name));
    const feed = readdirSync(hosted).find((n) => n.startsWith('latest-'));
    check(readdirSync(hosted).some((n) => n.endsWith('.krpatch')) && feed, 'a feed and a patch', readdirSync(hosted).join(', '));

    // Files and settings of the user stay out of it.
    const home = join(top, 'home');
    mkdirSync(home);
    const user = { KRATE_UPDATER_ALLOW_HTTP: '1', KRATE_UPDATER_FEED: `${url}/latest-{target}.json`, KRATE_UPDATER_HEALTH_GRACE_MS: '600000', KRATE_UPDATER_ROLLBACK_NO_RELAUNCH: '1', HOME: home, APPDATA: home, LOCALAPPDATA: home, XDG_DATA_HOME: home, XDG_CACHE_HOME: join(home, 'cache'), XDG_STATE_HOME: home, XDG_CONFIG_HOME: home };
    const version = () => run(program, ['--version'], top, user).out.trim();
    asked.length = 0;
    await running(program, 'the first release', user, async (origin, cookie, out) => {
      const offer = await call(origin, cookie, 'krate/updater.check', []);
      if (!check(offer.includes('"0.2.0"') && offer.includes('"delta":true'), 'it finds the update', `${offer}\n${out()}`)) return;
      const opened = await call(origin, cookie, 'krate/updater.download', []);
      const id = /"stream":"([^"]+)"/.exec(opened)?.[1];
      const told = await (await fetch(`${origin}/__krate/stream/${id}`, { headers: { cookie, origin } })).text();
      check(told.includes('"end":true') && asked.some((n) => n.endsWith('.krpatch')) && !asked.some((n) => n.endsWith(format)), 'it downloads the patch and nothing else', `${asked.join(', ')}\n${told}\n${out()}`);
      const applied = await call(origin, cookie, 'krate/updater.apply', []);
      check(!/"err(or)?"/.test(applied), 'it installs the update', `${applied}\n${out()}`);
      // Another feed is only for an app with `debug`, and only with this flag.
    }, ['--browser', '--dev']);
    if (!check(version() === 'My App 0.2.0', 'the app is the new one', version())) return;
    if (process.platform === 'darwin' && process.arch === 'arm64') {
      const signed = run('codesign', ['--verify', '--strict', program], top);
      check(signed.ok, 'its signature is right after the patch', signed.out);
    }
    await running(program, 'the new release', user, async () => {});
    const back = run(program, ['--browser'], top, user);
    check(version() === 'My App 0.1.0', 'the version before is back', `${version()}\n${back.out}`);
  } finally {
    server.close();
    writeFileSync(file('krate.config.ts'), config);
    writeFileSync(file('src/pages/about.tsx'), about);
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
    await waitFor(() => !existsSync(dir));
    check(!existsSync(dir), 'the uninstaller removes it');
  }
}

/** What the machine has, and what the app costs. */
async function measure() {
  const doctor = run(krate, ['native', 'doctor', app, '--json'], top);
  let items = [];
  try {
    items = JSON.parse(doctor.out).items;
  } catch {
    // Said below.
  }
  check(items.find((i) => i.name === 'krate-shell')?.status === 'ok', 'doctor finds the shell', doctor.out);
  if (go) {
    // Ctrl-C ends the app and not the command, which then keeps the profile. Windows cannot send it.
    const child = windows ? null : spawn(krate, ['native', 'profile', app, '--browser'], { cwd: top, env, detached: true });
    let said = '';
    for (const out of child ? [child.stdout, child.stderr] : []) out.on('data', (d) => (said += d));
    const ended = child && new Promise((done) => child.on('exit', done));
    if (child) {
      // Its host code runs once the app says that it is ready.
      await waitFor(() => /^ready$/m.test(said), () => child.exitCode !== null, 600);
      await sleep(1500);
      if (child.exitCode === null) process.kill(-child.pid, 'SIGINT');
      const code = await Promise.race([ended, sleep(60_000)]);
      check(code === 0 && existsSync(file('native.pgo')), 'a profile of the Go host', said);
      rmSync(file('native.pgo'), { force: true });
    }
  }
  if (process.env.KRATE_NATIVE_GUI !== '1') return;
  const memory = run(krate, ['native', 'profile', '--memory', '--idle', '0', app], top);
  if (!check(memory.ok, 'profile --memory', memory.out)) return;
  console.log(memory.out.slice(memory.out.indexOf('memory (')));
  const [first] = JSON.parse(read('dist-native/report.json')).memory.samples;
  check(first.app.total.pss > 1e7 && first.floor?.total.pss > 1e7, 'the memory in report.json', JSON.stringify(first));
}

function test() {
  const tested = run(krate, ['native', 'test', app], top);
  check(tested.ok, 'test in a real window', tested.out);
}

try {
  if (create()) {
    const only = process.env.KRATE_SMOKE_ONLY?.split(',');
    const wants = (part) => !only || only.includes(part);
    if (wants('build')) build();
    if (wants('release')) await release();
    if (wants('install') && process.env.KRATE_NATIVE_INSTALL === '1') await install();
    if (wants('sign') && process.env.KRATE_NATIVE_INSTALL === '1') await sign();
    if (wants('update')) await update();
    if (wants('measure')) await measure();
    if (wants('dev')) await develop();
    if (wants('test') && process.env.KRATE_NATIVE_GUI === '1') test();
  }
} finally {
  if (process.env.KRATE_SMOKE_KEEP === '1') console.log(`kept ${app}`);
  else await removeDir(top);
}
if (failures.length) {
  console.error(`\n${failures.length} failed:\n${failures.join('\n\n')}`);
  process.exit(1);
}
console.log('all native checks passed');
