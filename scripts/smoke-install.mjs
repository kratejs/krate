#!/usr/bin/env node
/**
 * Installs the packages a release would publish and runs them, the way a user
 * would. Unit tests and manifest checks all passed for two releases whose
 * install failed with EACCES, so this checks the outcome instead of a cause:
 * tarballs made by the publishing pnpm, installed by npm in a clean folder, and
 * scaffolded projects built by the installed `krate`. Every released package
 * is then installed together into one more project, where its entry points,
 * peer ranges and the versions the scaffolders write are checked.
 *
 * The version must not be on the registry yet, as at release time. npm would
 * otherwise install the published platform packages next to these tarballs, so
 * the result would say nothing about this release.
 *
 * Needs built JS packages and dist-platform/ for this machine:
 *   node scripts/set-version.mjs 0.0.0-smoke.0
 *   node scripts/build-platform-packages.mjs core-linux-x64
 *   node scripts/smoke-install.mjs
 *
 * On Alpine it picks core-linux-x64-musl, as @krate/core does at run time.
 * CI runs it on Linux, macOS and Windows, and in node:alpine.
 */

import { spawn, spawnSync } from 'node:child_process';
import { constants, accessSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { nativeShell, platforms, shells } from './platform-package.mjs';
import { releasePackages } from './release-packages.mjs';
import { platformFor, spawnPlan } from './smoke-helpers.mjs';
import { removeDir } from './smoke-cleanup.mjs';
import { installedNote } from './smoke-native-renderer.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const isWindows = process.platform === 'win32';
for (const key of ['KRATE_SHELL', 'KRATE_NATIVE_RENDERER', 'KRATE_NATIVE_WINDOW']) delete process.env[key];
// The packages the scaffolded projects build with.
const templateDirs = ['plugin', 'runtime', 'primitives', 'search', 'components', 'ts-plugin', 'tsconfig', 'base-docs-theme', 'core'];
const addonDirs = [...templateDirs, 'auth'];
// Each entry is [name, scaffolder, its options]. The projects are made by the
// scaffolders themselves, in a folder whose path has a space and a letter
// outside ASCII.
const templates = [
  ['app-react', 'create-krate-app', ['--template', 'react']],
  ['app-krate', 'create-krate-app', ['--template', 'krate', '--tailwind']],
  ['app-addons', 'create-krate-app', ['--with', 'auth,drizzle,vitest']],
  ['app-dashboard', 'create-krate-app', ['--template', 'dashboard']],
  ['docs', 'create-krate-docs', []],
];
const output = 'dist/index.html';

class SmokeError extends Error {}

function fail(message) {
  throw new SmokeError(message);
}

function run(command, args, cwd) {
  const plan = spawnPlan(command, args);
  const res = spawnSync(plan.command, plan.args, { cwd, encoding: 'utf8', shell: plan.shell });
  if (res.status !== 0) {
    const why = res.error ? `\n${res.error.message}` : '';
    fail(`${command} ${args.join(' ')} failed in ${cwd}${why}\n${res.stdout}\n${res.stderr}`);
  }
  return res.stdout;
}

function pack(dir, dest) {
  const before = new Set(readdirSync(dest));
  run('pnpm', ['pack', '--pack-destination', dest], dir);
  const made = readdirSync(dest).find((f) => !before.has(f));
  if (!made) fail(`pnpm pack wrote no tarball for ${dir}`);
  return join(dest, made);
}

/** The files a manifest points at: main, module, types, bin and exports. */
function manifestTargets(manifest) {
  const out = [];
  const walk = (value, where) => {
    if (typeof value === 'string') out.push([where, value]);
    else if (value && typeof value === 'object') for (const [key, inner] of Object.entries(value)) walk(inner, `${where}[${key}]`);
  };
  for (const field of ['main', 'module', 'types', 'typings']) if (typeof manifest[field] === 'string') out.push([field, manifest[field]]);
  walk(manifest.bin, 'bin');
  walk(manifest.exports, 'exports');
  return out;
}

function packageFiles(dir, prefix = '') {
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'node_modules') continue;
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) out.push(...packageFiles(join(dir, entry.name), rel));
    else out.push(rel);
  }
  return out;
}

function krateDeps(manifestPath, expected, what) {
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const deps = Object.entries({ ...manifest.dependencies, ...manifest.devDependencies }).filter(([name]) => name.startsWith('@krate/'));
  if (deps.length === 0) fail(`${what} wrote no @krate dependencies`);
  for (const [name, range] of deps) {
    if (range !== expected) fail(`${what} wrote ${name}@${range}, expected ${expected}`);
  }
}

// The scaffolders pin a stable release with a caret and a prerelease exactly
// (krateRange in create-krate-app/src/version.ts); krate native init always
// writes the exact version.
function scaffoldRange(version) {
  return version.includes('-') ? version : `^${version}`;
}

// Every released package installed together, as a user adds them. npm stops
// with ERESOLVE when a peer range does not accept this release, a manifest may
// point at a file the tarball lacks, and the scaffolders must write this
// release's version.
function checkEveryPackage(work, tarballs, version) {
  const app = join(work, 'all');
  mkdirSync(app);
  writeFileSync(join(app, 'package.json'), JSON.stringify({ name: 'krate-smoke-all', version: '0.0.0', private: true, type: 'module' }, null, 2));
  run('npm', ['install', '--no-audit', '--no-fund', ...tarballs], app);

  const importable = [];
  for (const dir of releasePackages) {
    const name = JSON.parse(readFileSync(join(root, 'packages', dir, 'package.json'), 'utf8')).name;
    const pkgDir = join(app, 'node_modules', ...name.split('/'));
    if (!existsSync(join(pkgDir, 'package.json'))) fail(`${name} was not installed`);
    const manifest = JSON.parse(readFileSync(join(pkgDir, 'package.json'), 'utf8'));
    if (manifest.version !== version) fail(`${name} installed as ${manifest.version}, expected ${version}`);
    for (const [where, target] of manifestTargets(manifest)) {
      if (!target.includes('*') && !existsSync(join(pkgDir, target))) fail(`${name}: ${where} is ${target}, which is not in the package`);
    }
    for (const file of packageFiles(pkgDir)) {
      // The files of a scaffolder's add-on belong to the project, tests included.
      if (!file.startsWith('addons/') && /\.test\.(?:d\.ts|[cm]?[jt]sx?)$/.test(file)) fail(`${name} ships the test file ${file}`);
    }
    if (name === '@krate/docs') {
      for (const file of ['INDEX.md', 'llms.txt', 'docs/index.md', 'docs/getting-started.md']) {
        if (!existsSync(join(pkgDir, file))) fail(`${name} does not ship ${file}`);
      }
    }
    // Packages built to JavaScript load in Node; the others ship TypeScript
    // source that krate compiles, and scaffolders run their CLI on import.
    if (name.startsWith('@krate/') && /\.js$/.test(manifest.main ?? '')) importable.push(name);
  }
  writeFileSync(join(app, 'import.mjs'), `for (const name of ${JSON.stringify(importable)}) await import(name);\n`);
  run('node', ['import.mjs'], app);

  run('npx', ['--no', '--', 'create-krate-app', 'scaffold-app', '--skip-install', '--no-git'], app);
  krateDeps(join(app, 'scaffold-app', 'package.json'), scaffoldRange(version), 'create-krate-app');
  checkAdd(join(app, 'scaffold-app'), version);
  run('npx', ['--no', '--', 'create-krate-docs', 'scaffold-docs', '--skip-install', '--no-git'], app);
  krateDeps(join(app, 'scaffold-docs', 'package.json'), scaffoldRange(version), 'create-krate-docs');
  run('npx', ['--no', 'krate', 'native', 'init', 'scaffold-native'], app);
  krateDeps(join(app, 'scaffold-native', 'package.json'), version, 'krate native init');
  return app;
}

// Signs in to the dashboard as a person without JavaScript does: the server
// renders the pages, runs the actions and writes the data file.
async function checkDashboard(app, command) {
  const port = await freePort();
  const base = `http://127.0.0.1:${port}`;
  const env = dotenv(app);
  const [program, args, vars] = command(String(port));
  const server = spawn(program, args, { cwd: app, env: { ...process.env, ...vars, AUTH_URL: base }, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  for (const stream of [server.stdout, server.stderr]) stream.on('data', (chunk) => (log += chunk));
  const cookies = new Map();
  const get = async (path, init = {}) => {
    const res = await fetch(base + path, { redirect: 'manual', ...init, headers: { cookie: [...cookies].map(([k, v]) => `${k}=${v}`).join('; '), origin: base, referer: `${base}/`, ...init.headers } });
    for (const line of res.headers.getSetCookie()) cookies.set(line.slice(0, line.indexOf('=')), line.slice(line.indexOf('=') + 1).split(';')[0]);
    return { status: res.status, location: res.headers.get('location') ?? '', text: await res.text() };
  };
  const signIn = async (password) => {
    const page = await get('/');
    const action = /<form[^>]*action="([^"]*__krate\/action[^"]*)"/.exec(page.text)?.[1].replaceAll('&amp;', '&');
    if (!action) fail(`the sign-in page has no form for the server:\n${page.text.slice(-2000)}`);
    return get(action, { method: 'POST', body: new URLSearchParams({ email: env.ADMIN_EMAIL, password, callbackUrl: '/dashboard' }) });
  };
  try {
    for (const end = Date.now() + 180_000; ; ) {
      if (server.exitCode !== null) fail(`the server ended with ${server.exitCode}`);
      try {
        await fetch(base);
        break;
      } catch (err) {
        if (Date.now() > end) fail(`the server did not answer: ${err.message}`);
        await new Promise((done) => setTimeout(done, 100));
      }
    }
    const out = await get('/dashboard/');
    if (out.status < 300 || out.status >= 400) fail(`the dashboard answered ${out.status} without a session`);
    const refused = await signIn('wrong');
    if (!refused.location.includes('error=CredentialsSignin')) fail(`a wrong password led to ${refused.status} ${refused.location}`);
    const done = await signIn(env.ADMIN_PASSWORD);
    if (!done.location.includes('/dashboard')) fail(`signing in led to ${done.status} ${done.location}\n${done.text.slice(0, 500)}`);
    const list = await get('/dashboard/customers/?q=opal');
    if (list.status !== 200 || !list.text.includes('Opal Eyewear') || list.text.includes('Alder Labs')) fail(`the customers page answered ${list.status}:\n${list.text.slice(-2000)}`);
    const missing = await get('/dashboard/customers/nobody/');
    if (missing.status !== 404 || !missing.text.includes('Customer not found')) fail(`an unknown customer answered ${missing.status}`);
    if (!existsSync(join(app, 'data', 'customers.json'))) fail('the dashboard wrote no data/customers.json');
  } catch (err) {
    fail(`app-dashboard: ${err.message}\n${log.slice(-3000)}`);
  } finally {
    const gone = new Promise((done) => server.once('exit', done));
    server.kill();
    await gone;
  }
}

/** The variables of the project's .env. */
function dotenv(app) {
  const lines = readFileSync(join(app, '.env'), 'utf8').split(/\r?\n/).filter((line) => /^[A-Z]/.test(line));
  return Object.fromEntries(lines.map((line) => [line.slice(0, line.indexOf('=')), line.slice(line.indexOf('=') + 1)]));
}

// AUTH_URL names the port before the server starts, so the system cannot pick
// it. A port it has just handed out may go to the next program that asks; these
// are below the ones it hands out.
async function freePort() {
  for (;;) {
    const port = 20000 + Math.floor(Math.random() * 10000);
    const free = await new Promise((done) => {
      const probe = createServer();
      probe.once('error', () => done(false));
      probe.listen(port, '127.0.0.1', () => probe.close(() => done(true)));
    });
    if (free) return port;
  }
}

// `add` in an existing project, run as a user does. It changes package.json and
// nothing else that exists.
function checkAdd(app, version) {
  const before = new Map(packageFiles(app).map((file) => [file, readFileSync(join(app, file), 'utf8')]));
  const cli = join(app, '..', 'node_modules', 'create-krate-app', 'dist', 'index.js');
  const said = run('node', [cli, 'add', 'auth', 'vitest', '--skip-install'], app);
  if (!said.includes('Left to do')) fail(`create-krate-app add printed no next steps:\n${said}`);
  for (const [file, text] of before) {
    if (file !== 'package.json' && readFileSync(join(app, file), 'utf8') !== text) fail(`create-krate-app add changed ${file}`);
  }
  for (const file of ['src/auth.ts', 'src/api/auth/[...all].ts', 'vitest.config.ts']) if (!existsSync(join(app, file))) fail(`create-krate-app add wrote no ${file}`);
  krateDeps(join(app, 'package.json'), scaffoldRange(version), 'create-krate-app add');
}

async function main() {
  const target = platformFor(platforms);
  if (!target) fail(`no platform package for ${process.platform}-${process.arch}`);
  const platformDir = join(root, 'dist-platform', target.pkg);
  if (!existsSync(join(platformDir, 'bin', `krate${target.ext}`))) {
    fail(`${platformDir} has no binary; run node scripts/build-platform-packages.mjs ${target.pkg} first`);
  }

  const skipIfPublished = process.argv.includes('--skip-if-published') || process.env.GITHUB_REF_TYPE === 'tag';
  const version = JSON.parse(readFileSync(join(platformDir, 'package.json'), 'utf8')).version;
  const other = platforms.find((t) => t.pkg !== target.pkg);
  const lookup = spawnPlan('npm', ['view', `@krate/${other.pkg}@${version}`, 'version']);
  const published = spawnSync(lookup.command, lookup.args, { encoding: 'utf8', shell: lookup.shell });
  if (published.status === 0 && published.stdout.trim() !== '') {
    if (skipIfPublished) {
      console.log(`smoke-install: @krate/${other.pkg}@${version} is already on npm (resumed release); skipping tarball install smoke test`);
      return;
    }
    fail(`@krate/${other.pkg}@${version} is already on npm, so it would be installed instead of this build; run scripts/set-version.mjs with an unpublished version`);
  }
  if (published.status !== 0 && !/E404|404/.test(`${published.stderr}${published.stdout}`)) {
    console.warn(`smoke-install: could not ask npm whether ${version} is published (${(published.stderr || published.error?.message || '').trim().split('\n')[0]}); continuing`);
  }

  const work = mkdtempSync(join(tmpdir(), 'krate-smoke-'));
  try {
    const tarballDir = join(work, 'tarballs');
    mkdirSync(tarballDir);
    const platformTarball = pack(platformDir, tarballDir);
    const packed = new Map(releasePackages.map((dir) => [dir, pack(join(root, 'packages', dir), tarballDir)]));
    const projects = join(work, 'my projects \u00E9');
    mkdirSync(projects);

    for (const [template, scaffolder, options] of templates) {
      const app = join(projects, template);
      run('node', [join(root, 'packages', scaffolder, 'dist', 'index.js'), template, ...options, '--skip-install', '--no-git'], projects);
      const tarballs = [platformTarball, ...(/addons|dashboard/.test(template) ? addonDirs : templateDirs).map((dir) => packed.get(dir))];

      // @krate/* are not on the registry at this version yet, so they come from
      // the tarballs. Everything else installs as it would for a user.
      const manifestPath = join(app, 'package.json');
      const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
      manifest.name = 'krate-smoke';
      for (const field of ['dependencies', 'devDependencies']) {
        for (const name of Object.keys(manifest[field] ?? {})) {
          if (name.startsWith('@krate/')) delete manifest[field][name];
        }
      }
      writeFileSync(manifestPath, JSON.stringify(manifest, null, 2));
      run('npm', ['install', '--no-audit', '--no-fund', ...tarballs], app);

      // Run the binary directly first: the wrapper repairs a lost exec bit, which
      // would hide a package published without it.
      const binary = join(app, 'node_modules', '@krate', target.pkg, 'bin', `krate${target.ext}`);
      if (!isWindows) {
        try {
          accessSync(binary, constants.X_OK);
        } catch {
          fail(`${binary} was installed without the executable bit`);
        }
      }
      const direct = run(binary, ['version'], app);
      if (!direct.includes(version)) fail(`the binary reports ${direct.trim()}, expected ${version}`);

      // The shells sit next to the compiler, and the compiler finds them there.
      for (const name of [...shells.map((s) => s.name), nativeShell]) {
        const shell = join(app, 'node_modules', '@krate', target.pkg, 'bin', name + target.ext);
        if (!existsSync(shell)) fail(`${shell} is missing from the platform package`);
        if (!isWindows) {
          try {
            accessSync(shell, constants.X_OK);
          } catch {
            fail(`${shell} was installed without the executable bit`);
          }
        }
        let report;
        try {
          report = JSON.parse(run(shell, ['--doctor'], app));
        } catch (err) {
          fail(`${name} --doctor did not print JSON: ${err.message}`);
        }
        if (report.schema !== 1) fail(`${name} --doctor reported schema ${report.schema}`);
        // The system may lack the webview runtime, but all shipped shells
        // must have the platform backend linked, including the lean variant.
        if (!report.webview?.name) fail(`${name} was built without the system webview`);
        if (name === nativeShell && !report.renderers?.native) fail(`${name} was built without the native renderer`);
      }
      const doctor = spawnSync(binary, ['native', 'doctor', '--json'], { cwd: app, encoding: 'utf8' });
      let found;
      try {
        found = JSON.parse(doctor.stdout).items.find((i) => i.name === 'krate-shell');
      } catch (err) {
        fail(`krate native doctor --json did not print JSON: ${err.message}`);
      }
      // The webview may be absent on a CI runner; the shell lookup must not be.
      if (found?.status !== 'ok') fail(`krate native doctor did not find the shell next to krate: ${JSON.stringify(found)}`);

      const viaNpx = run('npx', ['--no', 'krate', 'version'], app);
      if (!viaNpx.includes(version)) fail(`npx krate version printed ${viaNpx.trim()}, expected ${version}`);
      // The wrapper has no list of commands: a bare krate is the compiler's help
      // (and the exit code, in words).
      const bare = spawnSync(binary, [], { cwd: app, encoding: 'utf8' });
      const wrapped = spawnSync(process.execPath, [join(app, 'node_modules', '@krate', 'core', 'bin', 'krate.js')], { cwd: app, encoding: 'utf8' });
      const text = (r) => r.stdout + r.stderr;
      if (!text(wrapped).includes(text(bare)) || wrapped.status !== bare.status) fail(`krate without a command differs from the compiler's help (exit ${wrapped.status}, expected ${bare.status}):\n${text(wrapped)}`);
      for (const name of ['init', 'create']) if (!new RegExp(`\\b${name}\\b`).test(text(bare))) fail(`the help of krate does not list ${name}`);
      run('npx', ['--no', 'krate', 'build'], app);
      if (!existsSync(join(app, output))) fail(`${template}: krate build wrote no ${output}`);
      if (options.includes('--with')) run('npm', ['test'], app);
      if (template === 'app-dashboard') {
        await checkDashboard(app, (port) => [binary, ['start', '--port', port], {}]);
        run('npx', ['--no', 'krate', 'deploy', '--target', 'node'], app);
        await checkDashboard(app, (port) => [process.execPath, [join('dist', '.krate', 'server', 'server.mjs')], { ...dotenv(app), PORT: port }]);
      }
      console.log(`smoke-install: ${template} ok (${target.pkg})`);
    }
    const all = checkEveryPackage(work, [platformTarball, ...packed.values()], version);
    await installedNote(all, target, version);
    console.log(`smoke-install: ${releasePackages.length} packages ok`);
  } finally {
    // Windows can hold a just-run executable for a moment; a leftover temp
    // folder must not turn a passing run into a failure.
    try {
      await removeDir(work);
    } catch (err) {
      console.warn(`smoke-install: could not remove ${work}: ${err.message}`);
    }
  }
}

try {
  await main();
} catch (err) {
  if (!(err instanceof SmokeError)) throw err;
  console.error(`smoke-install: ${err.message}`);
  process.exit(1);
}
