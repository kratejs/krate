import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

// Runs the built wrapper from a node_modules folder. The "compiler" is Node
// with a preload that logs each start, so this works on Windows too.
const core = join(dirname(fileURLToPath(import.meta.url)), '..');
const built = existsSync(join(core, 'dist', 'cli.js'));

function platformPackage(): string {
  const musl = process.platform === 'linux' && process.arch === 'x64' && !(process.report.getReport() as { header: { glibcVersionRuntime?: string } }).header.glibcVersionRuntime;
  return `core-${process.platform}-${process.arch}${musl ? '-musl' : ''}`;
}

describe.skipIf(!built)('starting the compiler', () => {
  let root: string;
  let log: string;
  let preload: string;
  let binary: string;
  let manifest: string;

  beforeAll(() => {
    root = mkdtempSync(join(realpathSync.native(tmpdir()), 'krate start '));
    const scope = join(root, 'node_modules', '@krate');
    const platform = join(scope, platformPackage());
    mkdirSync(join(scope, 'core', 'bin'), { recursive: true });
    mkdirSync(join(scope, 'core', 'dist'));
    mkdirSync(join(platform, 'bin'), { recursive: true });
    for (const name of ['cli.js', 'binary.js', 'spawn.js']) copyFileSync(join(core, 'dist', name), join(scope, 'core', 'dist', name));
    copyFileSync(join(core, 'bin', 'krate.js'), join(scope, 'core', 'bin', 'krate.js'));
    writeFileSync(join(scope, 'core', 'package.json'), '{"version":"1.2.3","type":"module"}');
    binary = join(platform, 'bin', process.platform === 'win32' ? 'krate.exe' : 'krate');
    if (process.platform === 'win32') {
      copyFileSync(process.execPath, binary);
    } else {
      symlinkSync(process.execPath, binary);
    }
    manifest = join(platform, 'package.json');
    log = join(root, 'starts.log');
    preload = join(root, 'preload.cjs');
    writeFileSync(
      preload,
      `const args = process.argv.slice(1);
if (!/krate\\.js$/.test(args[0] ?? '')) {
  require('node:fs').appendFileSync(process.env.START_LOG, JSON.stringify(args.map((a) => require('node:path').basename(a))) + '\\n');
  if (args.length === 0) console.log('help of the compiler');
  if (/version$/.test(args[0] ?? '')) console.log('krate 9.9.9');
  process.exit(args.length === 0 ? 3 : 0);
}
`,
    );
  });

  afterAll(() => rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }));

  function run(args: string[], platformVersion: string, env: NodeJS.ProcessEnv = {}) {
    writeFileSync(manifest, JSON.stringify({ version: platformVersion }));
    rmSync(log, { force: true });
    const res = spawnSync(process.execPath, [join(root, 'node_modules', '@krate', 'core', 'bin', 'krate.js'), ...args], {
      encoding: 'utf-8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, KRATE_BINARY: '', ...env, START_LOG: log, NODE_OPTIONS: `--require "${preload.replaceAll('\\', '/')}"` },
    });
    const starts = existsSync(log) ? readFileSync(log, 'utf-8').trim().split('\n').map((l) => JSON.parse(l)) : [];
    return { res, starts };
  }

  it('starts an installed compiler once', () => {
    const { res, starts } = run(['build'], '1.2.3');
    expect(res.stderr).toBe('');
    expect(starts).toEqual([['build']]);
  });

  it('warns about a platform package of another version, still with one start', () => {
    const { res, starts } = run(['build'], '1.2.2');
    expect(res.stderr).toContain('the krate binary is v1.2.2 but @krate/core is v1.2.3');
    expect(starts).toEqual([['build']]);
  });

  it('leaves help to the compiler, with its output and exit code', () => {
    const { res, starts } = run([], '1.2.3');
    expect(res.stdout).toBe('help of the compiler\n');
    expect(res.status).toBe(3);
    expect(starts).toEqual([[]]);
    for (const args of [['help', 'build'], ['no-such-command']]) {
      expect(run(args, '1.2.3').starts).toEqual([args]);
    }
  });

  it('asks a KRATE_BINARY for its version', () => {
    const { res, starts } = run(['build'], '1.2.3', { KRATE_BINARY: process.execPath });
    expect(res.stderr).toContain('the krate binary is v9.9.9');
    expect(starts).toEqual([['version'], ['build']]);
  });
});

describe('commands of the wrapper', () => {
  it('are init and create, and the help of the compiler lists both', () => {
    const own = [...readFileSync(join(core, 'src', 'cli.ts'), 'utf-8').matchAll(/case '([^']+)'/g)].map((m) => m[1]);
    expect(own).toEqual(['init', 'create', 'version']);
    const cli = join(core, '..', '..', 'crates', 'krate-cli', 'src');
    const help = ['help.rs', 'main.rs'].map((f) => join(cli, f)).filter(existsSync).map((f) => readFileSync(f, 'utf-8')).join('\n');
    for (const name of ['init', 'create']) expect(help).toMatch(new RegExp(`\\b${name}\\b`));
  });
});
