#!/usr/bin/env node
// Benchmark orchestrator.
//
//   node src/run.mjs build [--filter <id>] [--runs N]
//   node src/run.mjs api   [--filter <id>] [--duration ms] [--connections N]
//   node src/run.mjs all   [same flags]
//   node src/run.mjs report
import os from 'node:os';
import { existsSync, statSync, writeFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { BUILD_FRAMEWORKS, API_FRAMEWORKS, SSR_FRAMEWORKS, exeName } from './lib/frameworks.mjs';
import {
  pkgRoot,
  run,
  timed,
  freePort,
  waitForUrl,
  dirSize,
  jsGzipSize,
  readJson,
  rmrf,
} from './lib/exec.mjs';
import { loadTest } from './lib/loadtest.mjs';
import { measurePageJs } from './lib/pagejs.mjs';
import { median, formatMs, writeResults, renderMarkdown } from './lib/report.mjs';

const RESULTS_DIR = join(pkgRoot, 'results');
const repoRoot = join(pkgRoot, '..', '..');
// The docs site reads published scores from here (see `publish`).
const WEB_DATA = join(repoRoot, 'packages', 'web', 'src', 'data', 'benchmarks.json');

function log(...a) {
  process.stdout.write(a.join(' ') + '\n');
}
function warn(...a) {
  process.stderr.write('[warn] ' + a.join(' ') + '\n');
}

function detectPm() {
  const ua = process.env.npm_config_user_agent ?? '';
  if (ua.startsWith('pnpm')) return 'pnpm';
  if (ua.startsWith('yarn')) return 'yarn';
  if (ua.startsWith('bun')) return 'bun';
  return 'npm';
}

// One autocannon process tops out around 20k req/s, so spread the client over a
// few worker threads, leaving most cores for the server under test.
function defaultClientWorkers() {
  return Math.min(4, Math.max(1, Math.floor(os.cpus().length / 3)));
}

function parseArgs(argv) {
  const opts = {
    command: 'all',
    filter: null,
    runs: 3,
    durationMs: 5000,
    connections: 32,
    connectionsList: [32],
    clientWorkers: defaultClientWorkers(),
    pm: detectPm(),
  };
  const args = argv.slice(2);
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    switch (a) {
      case 'build':
      case 'api':
      case 'ssr':
      case 'all':
      case 'report':
      case 'publish':
        opts.command = a;
        break;
      case '--filter':
        opts.filter = args[++i];
        break;
      case '--runs':
        opts.runs = parseInt(args[++i], 10) || 3;
        break;
      case '--duration':
        opts.durationMs = parseInt(args[++i], 10) || 5000;
        break;
      case '--connections': {
        // Single value or a comma-separated sweep (e.g. 16,64,256).
        const list = String(args[++i])
          .split(',')
          .map((n) => parseInt(n, 10))
          .filter((n) => Number.isFinite(n) && n > 0);
        opts.connectionsList = list.length ? list : [32];
        opts.connections = opts.connectionsList[0];
        break;
      }
      case '--client-workers':
        opts.clientWorkers = Math.max(1, parseInt(args[++i], 10) || 1);
        break;
      case '--pm':
        opts.pm = args[++i];
        break;
      case '-h':
      case '--help':
        log(HELP);
        process.exit(0);
        break;
      default:
        warn(`unknown option: ${a}`);
        process.exit(1);
    }
  }
  return opts;
}

const HELP = `
Usage: node src/run.mjs <build|api|ssr|all|report|publish> [options]

Commands:
  build    Time cold production builds across frameworks
  api      Measure API throughput across servers
  ssr      Measure SSR page throughput (runtime TSX on Opon, Node and Bun)
  all      Run build + api + ssr (default)
  report   Print the latest results as Markdown
  publish  Copy the latest full run into packages/web (benchmarks.json and the
           docs page generated from it)

Options:
  --filter <id>     Only run one target (e.g. krate, nextjs, krate-ssr-tsx-opon)
  --runs N          Number of build timing runs (default 3)
  --duration ms     Load-test duration (default 5000)
  --connections N   Load-test concurrency; a comma list sweeps the SSR test
                    (e.g. --connections 16,64,256). Default 32
  --client-workers N  autocannon worker threads driving the load (default
                    min(4, max(1, cpus/3)); 1 = single process). The built-in
                    fallback client is always single-process
  --pm <name>       Package manager for installs: npm|pnpm|yarn|bun (default: detected)

Dependencies are installed automatically the first time a fixture is run. The
SSR fixtures use the monorepo @krate/runtime, so run \`pnpm build\` first.
`;

// The Rust workspace lives at the repository root. Never silently benchmark
// a legacy compiler when the current binary is missing.
async function ensureKrateBin() {
  if (process.env.KRATE_BIN) {
    const bin = resolve(process.env.KRATE_BIN);
    if (!existsSync(bin)) throw new Error('Missing KRATE_BIN: ' + bin);
    log('using KRATE_BIN=' + bin);
    return bin;
  }
  const res = await run('cargo', ['build', '--release', '-p', 'krate-cli'], { cwd: repoRoot });
  if (res.code !== 0) throw new Error('failed to build Rust krate CLI: ' + res.stderr);
  return resolve(repoRoot, process.env.CARGO_TARGET_DIR || 'target', 'release', exeName('krate-rs'));
}

async function collectMeta() {
  const go = await run('go', ['version']);
  const rustc = await run('rustc', ['--version']);
  const rev = await run('git', ['rev-parse', '--short', 'HEAD'], { cwd: pkgRoot });
  // Only the code that shapes the scores counts toward -dirty.
  const dirty = await run('git', ['status', '--porcelain', '--', 'crates', 'packages/compiler', 'packages/runtime', 'packages/benchmark'], { cwd: repoRoot });
  const bun = await run('bun', ['--version']);
  return {
    commit: rev.code === 0 ? rev.stdout.trim() + (dirty.stdout.trim() ? '-dirty' : '') : null,
    bun: bun.code === 0 ? bun.stdout.trim() : null,
    date: new Date().toISOString(),
    loadAverageStart: process.platform === 'win32' ? null : Math.round(os.loadavg()[0] * 100) / 100,
    node: process.version,
    go: go.stdout.trim().replace(/^go version go/, 'go'),
    rust: rustc.code === 0 ? rustc.stdout.trim() : null,
    os: `${os.type()} ${os.release()}`,
    arch: process.arch,
    cpus: os.cpus().length,
    model: os.cpus()[0]?.model ?? '',
  };
}

function fixtureDir(id) {
  return join(pkgRoot, 'fixtures', id);
}

// depsAreFresh reports whether the fixture's installed dependencies match its
// package.json/lockfile. A stamp written after each successful install is
// compared against those inputs, so a changed dependency list triggers a
// reinstall while unchanged fixtures are skipped.
function depsAreFresh(dir) {
  const stamp = join(dir, 'node_modules', '.krate-bench-stamp');
  if (!existsSync(stamp)) return false;
  try {
    const stampMs = statSync(stamp).mtimeMs;
    const newest = Math.max(
      ...['package.json', 'package-lock.json', 'pnpm-lock.yaml', 'yarn.lock', 'bun.lockb', 'bun.lock']
        .map((f) => join(dir, f))
        .filter(existsSync)
        .map((f) => statSync(f).mtimeMs),
    );
    return newest <= stampMs;
  } catch {
    return false;
  }
}

async function maybeInstall(fw, opts) {
  if (!fw.install) return true;
  const dir = fixtureDir(fw.fixture);
  if (depsAreFresh(dir)) return true;
  log(`installing ${fw.name} (${opts.pm})...`);
  // --ignore-scripts: no fixture needs lifecycle scripts, and pnpm otherwise
  // fails the install with ERR_PNPM_IGNORED_BUILDS (exit non-zero).
  const args = ['install', '--ignore-scripts'];
  // Fixtures live inside the monorepo, so pnpm would otherwise operate on the
  // workspace root and never create the fixture's own node_modules.
  if (opts.pm === 'pnpm') args.push('--ignore-workspace');
  const res = await run(opts.pm, args, { cwd: dir });
  if (res.code !== 0) {
    warn(`install failed for ${fw.name}:\n${res.stderr.slice(-500)}`);
    return false;
  }
  writeFileSync(join(dir, 'node_modules', '.krate-bench-stamp'), String(Date.now()));
  return true;
}

async function installedVersion(pkgName, dir) {
  const p = join(dir, 'node_modules', pkgName, 'package.json');
  if (!existsSync(p)) return null;
  try {
    return (await readJson(p)).version ?? null;
  } catch {
    return null;
  }
}

// cleanBuildState removes a fixture's output directory and build caches so the
// next build starts cold. Installed dependencies are kept.
async function cleanBuildState(dir, fw) {
  for (const rel of [fw.outDir, ...(fw.cleanPaths ?? [])]) {
    await rmrf(join(dir, rel));
  }
}

async function runBuild(opts, krateBin) {
  const rows = [];
  for (const fw of BUILD_FRAMEWORKS) {
    if (opts.filter && fw.id !== opts.filter) continue;
    if (!(await maybeInstall(fw, opts))) continue;

    const dir = fixtureDir(fw.fixture);
    const ctx = { workDir: dir, krateBin };

    const times = [];
    for (let i = 0; i < opts.runs; i++) {
      // Cold build: drop output and build caches first (not timed), then redo
      // any prebuild step whose output lives in a cleaned directory.
      await cleanBuildState(dir, fw);
      if (fw.prebuild) {
        const p = fw.prebuild(ctx);
        await run(p.cmd, p.args, { cwd: p.cwd ?? dir });
      }
      if (fw.setup) await fw.setup(ctx);
      const s = fw.build(ctx);
      const t = await timed(s.cmd, s.args, { cwd: s.cwd ?? dir });
      if (t.code !== 0) {
        warn(`${fw.name} build failed:\n${t.stderr.slice(-600)}`);
        times.length = 0;
        break;
      }
      times.push(t.ms);
    }
    if (!times.length) continue;

    const version = fw.versionPackage ? await installedVersion(fw.versionPackage, dir) : 'source';
    const outputBytes = await dirSize(join(dir, fw.outDir));
    const clientJsGzipBytes = fw.clientJs ? await jsGzipSize(join(dir, fw.clientJs.dir), fw.clientJs.skip) : null;
    // JS a visitor downloads on first load of the page, measured in a browser
    // against the build that was just timed.
    let page = null;
    if (fw.serve) {
      page = await measurePageJs(fw.serve, dir);
      if (page.error) warn(`${fw.name} page JS not measured: ${page.error}`);
      else if (!page.hydrated) {
        warn(`${fw.name}: the counter did not update after load; page JS may be incomplete`);
        continue;
      }
    }
    // Next.js 16 builds with Turbopack by default; older versions use webpack.
    const bundler = fw.id === 'nextjs' && version ? (parseInt(version, 10) >= 16 ? 'Turbopack' : 'webpack') : null;
    rows.push({
      id: fw.id,
      name: fw.name,
      version,
      bundler,
      medianMs: Math.round(median(times)),
      bestMs: Math.min(...times),
      outputBytes,
      clientJsGzipBytes,
      pageJsGzipBytes: page?.gzipBytes ?? null,
      pageJsRawBytes: page?.rawBytes ?? null,
      pageJsRequests: page?.requests ?? null,
      runs: times,
    });
    log(
      `  ${fw.name}: median ${formatMs(median(times))}, best ${formatMs(Math.min(...times))}, output ${outputBytes} B, ` +
        `emitted JS ${clientJsGzipBytes} B gz, page JS ${page?.gzipBytes ?? '-'} B gz in ${page?.requests ?? '-'} requests`,
    );
  }
  return rows;
}

async function runApi(opts, krateBin) {
  const rows = [];
  for (const fw of API_FRAMEWORKS) {
    if (opts.filter && fw.id !== opts.filter) continue;
    if (fw.available) {
      const why = await fw.available();
      if (why) {
        warn(`${fw.name} skipped: ${why}`);
        continue;
      }
    }
    if (!(await maybeInstall(fw, opts))) continue;

    const dir = fixtureDir(fw.fixture);
    const ctx = { workDir: dir, krateBin };

    try {
      await fw.prepare(ctx);
    } catch (err) {
      warn(`${fw.name} prepare failed: ${err.message}`);
      continue;
    }

    const port = await freePort();
    const handle = await fw.start(ctx, port);
    const url = `http://127.0.0.1:${port}${fw.path}`;
    const ready = await waitForUrl(url);
    if (!ready) {
      warn(`${fw.name} did not become ready; skipping`);
      await handle.stop();
      continue;
    }

    try {
      const response = await fetch(url);
      const body = await response.json();
      if (!response.ok || body.message !== 'hello' || body.id !== 42) throw new Error('unexpected JSON');
    } catch (err) {
      warn(fw.name + ' failed API verification: ' + err.message);
      await handle.stop();
      continue;
    }

    const result = await loadTest(url, {
      durationMs: opts.durationMs,
      connections: opts.connections,
      clientWorkers: opts.clientWorkers,
    });
    await handle.stop();

    rows.push({
      id: fw.id,
      name: fw.name,
      rps: result.rps,
      p50: result.latency.p50,
      p99: result.latency.p99,
      errors: result.errors,
      requests: result.requests,
      durationMs: result.durationMs,
    });
    log(`  ${fw.name}: ${result.rps.toLocaleString()} req/s, p50 ${result.latency.p50}ms, p99 ${result.latency.p99}ms`);
  }
  return rows;
}

async function runSsr(opts, krateBin) {
  const rows = [];
  for (const fw of SSR_FRAMEWORKS) {
    if (opts.filter && fw.id !== opts.filter) continue;
    if (fw.sidecar === 'bun') {
      const b = await run('bun', ['--version']);
      if (b.code !== 0) {
        warn(`bun not available; skipping ${fw.name}`);
        continue;
      }
    }

    const dir = fixtureDir(fw.fixture);
    const ctx = { workDir: dir, krateBin };

    try {
      await fw.prepare(ctx);
    } catch (err) {
      warn(`${fw.name} prepare failed: ${err.message}`);
      continue;
    }

    const port = await freePort();
    const handle = await fw.start(ctx, port);
    const url = `http://127.0.0.1:${port}${fw.path}`;
    const ready = await waitForUrl(url);
    if (!ready) {
      warn(`${fw.name} did not become ready; skipping`);
      await handle.stop();
      continue;
    }

    // Warm up: the first hit builds caches; a streaming page also proves the
    // runtime region renders (a broken region would still 200 with a shell).
    try {
      const warm = await fetch(url);
      const body = await warm.text();
      if (!warm.ok || !body.includes('row-49')) throw new Error('missing final row');
    } catch (err) {
      warn(fw.name + ' failed SSR verification: ' + err.message);
      await handle.stop();
      continue;
    }

    // Sweep concurrency levels so single-core vs multi-core scaling is visible.
    const levels = opts.connectionsList?.length ? opts.connectionsList : [opts.connections];
    for (const conn of levels) {
      const result = await loadTest(url, {
        durationMs: opts.durationMs,
        connections: conn,
        clientWorkers: opts.clientWorkers,
      });
      rows.push({
        id: fw.id,
        name: fw.name,
        impl: fw.impl,
        sidecar: fw.sidecar,
        connections: conn,
        rps: result.rps,
        p50: result.latency.p50,
        p99: result.latency.p99,
        errors: result.errors,
        requests: result.requests,
        durationMs: result.durationMs,
      });
      log(`  ${fw.name} @ ${conn} conn: ${result.rps.toLocaleString()} req/s, p50 ${result.latency.p50}ms, p99 ${result.latency.p99}ms`);
    }
    await handle.stop();
  }
  return rows;
}

// publish copies the latest full run into the docs site's data file and
// regenerates the docs page from it, so every published score has one source.
async function publish() {
  let results;
  try {
    results = await readJson(join(RESULTS_DIR, 'latest.json'));
  } catch {
    warn('no results yet - run `node src/run.mjs all` first');
    process.exit(1);
  }
  const missing = [];
  const have = (rows, list) => {
    const ids = new Set((rows ?? []).map((r) => r.id));
    for (const fw of list) if (!ids.has(fw.id)) missing.push(fw.id);
  };
  have(results.build, BUILD_FRAMEWORKS);
  // Optional targets (experimental runtimes that need extra tools) are
  // published when a run has them, and never required.
  have(results.api, API_FRAMEWORKS.filter((fw) => !fw.optional));
  have(results.ssr, SSR_FRAMEWORKS);
  for (const r of results.build ?? []) if (r.pageJsGzipBytes == null) missing.push(`${r.id} page JS`);
  for (const row of [...(results.api ?? []), ...(results.ssr ?? [])]) {
    if (row.errors !== 0 || !(row.rps > 0)) missing.push(row.id + ' valid responses');
  }
  for (const level of results.ssrMeta?.connectionsList ?? []) {
    for (const fw of SSR_FRAMEWORKS) {
      if (!results.ssr?.some(r => r.id === fw.id && r.connections === level)) missing.push(fw.id + ' at ' + level);
    }
  }
  if (results.meta?.filter || missing.length) {
    warn(`refusing to publish a partial run (missing: ${missing.join(', ') || 'filtered run'}); run \`node src/run.mjs all\``);
    process.exit(1);
  }
  const pick = (rows, keys) => rows.map((r) => Object.fromEntries(keys.map((k) => [k, r[k] ?? null])));
  const data = {
    meta: results.meta,
    buildMeta: results.buildMeta,
    apiMeta: results.apiMeta,
    ssrMeta: results.ssrMeta,
    build: pick(results.build, [
      'id',
      'name',
      'version',
      'bundler',
      'medianMs',
      'bestMs',
      'outputBytes',
      'clientJsGzipBytes',
      'pageJsGzipBytes',
      'pageJsRawBytes',
      'pageJsRequests',
    ]),
    api: pick(results.api, ['id', 'name', 'rps', 'p50', 'p99', 'errors']),
    ssr: pick(results.ssr, ['id', 'name', 'impl', 'sidecar', 'connections', 'rps', 'p50', 'p99', 'errors']),
  };
  writeFileSync(WEB_DATA, JSON.stringify(data, null, 2) + '\n');
  log(`wrote ${relative(repoRoot, WEB_DATA)}`);
  const res = await run('node', [join(repoRoot, 'scripts', 'sync-benchmarks.mjs')], { cwd: repoRoot });
  process.stdout.write(res.stdout);
  if (res.code !== 0) {
    warn(res.stderr);
    process.exit(1);
  }
}

async function main() {
  const opts = parseArgs(process.argv);

  if (opts.command === 'report') {
    try {
      const results = await readJson(join(RESULTS_DIR, 'latest.json'));
      process.stdout.write(renderMarkdown(results));
    } catch {
      warn('no results yet - run `node src/run.mjs all` first');
      process.exit(1);
    }
    return;
  }
  if (opts.command === 'publish') {
    await publish();
    return;
  }

  const meta = await collectMeta();
  meta.filter = opts.filter;
  const krateBin = await ensureKrateBin();

  const results = {
    meta,
    build: null,
    api: null,
    ssr: null,
    buildMeta: { runs: opts.runs },
    apiMeta: { connections: opts.connections, durationMs: opts.durationMs, clientWorkers: opts.clientWorkers },
    ssrMeta: { connectionsList: opts.connectionsList, durationMs: opts.durationMs, clientWorkers: opts.clientWorkers },
  };

  if (opts.command === 'build' || opts.command === 'all') {
    log('\n- build time -');
    results.build = await runBuild(opts, krateBin);
  }
  if (opts.command === 'api' || opts.command === 'all') {
    log('\n- api throughput -');
    results.api = await runApi(opts, krateBin);
  }
  if (opts.command === 'ssr' || opts.command === 'all') {
    log('\n- ssr page throughput -');
    results.ssr = await runSsr(opts, krateBin);
  }

  meta.loadAverageEnd = process.platform === 'win32' ? null : Math.round(os.loadavg()[0] * 100) / 100;
  const out = await writeResults(results, RESULTS_DIR);
  log('\n' + out.markdown);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
