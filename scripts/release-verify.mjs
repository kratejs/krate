#!/usr/bin/env node
/**
 * Builds a small site with a release and serves it on plain Debian and Alpine,
 * where there is no Node: a static page, a page rendered per request and an API
 * route.
 *
 *   node scripts/release-verify.mjs 0.7.0-alpha.8   the packages on npm
 *   node scripts/release-verify.mjs --local         the ones in this checkout
 *
 * Needs Node and Docker, on Linux x64.
 */
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const wanted = process.argv[2];
if (!wanted) {
  console.error('usage: node scripts/release-verify.mjs <version>|--local');
  process.exit(2);
}

function run(command, args, cwd, quiet = false) {
  const res = spawnSync(command, args, { cwd, encoding: 'utf8' });
  if (res.status !== 0 && !quiet) throw new Error(`${command} ${args.join(' ')} failed\n${res.error?.message ?? ''}${res.stdout}${res.stderr}`);
  return res.stdout.trim();
}

const work = mkdtempSync(join(tmpdir(), 'krate-verify-'));
const site = join(work, 'site');
const programs = join(work, 'programs');
const file = (path, text) => {
  mkdirSync(dirname(join(site, path)), { recursive: true });
  writeFileSync(join(site, path), text);
};

function packed() {
  const to = join(work, 'tarballs');
  mkdirSync(to);
  const tarball = (dir) => {
    const before = new Set(readdirSync(to));
    run('pnpm', ['pack', '--pack-destination', to], join(root, dir));
    return join(to, readdirSync(to).find((f) => !before.has(f)));
  };
  return {
    install: ['packages/plugin', 'packages/runtime', 'packages/core', 'dist-platform/core-linux-x64'].map(tarball),
    musl: () => tarball('dist-platform/core-linux-x64-musl'),
  };
}

const published = {
  install: [`@krate/core@${wanted}`, `@krate/runtime@${wanted}`],
  musl: () => join(work, run('npm', ['pack', `@krate/core-linux-x64-musl@${wanted}`, '--silent'], work)),
};

async function serves(image, program) {
  const id = run('docker', ['run', '-d', '--rm', '-p', '127.0.0.1::8080', '-v', `${site}:/site`, '-v', `${program}:/krate:ro`, '-w', '/site', image, '/krate', 'start', '--host', '0.0.0.0', '--port', '8080']);
  try {
    const base = `http://${run('docker', ['port', id, '8080']).split('\n')[0]}`;
    const get = async (path) => {
      const res = await fetch(base + path);
      return `${res.status} ${await res.text()}`;
    };
    for (let i = 0; ; i++) {
      try {
        await get('/');
        break;
      } catch (err) {
        if (i > 100) throw new Error(`the server did not answer: ${err.message}`);
        await sleep(200);
      }
    }
    for (const [path, want] of [['/', 'A static page'], ['/now/?name=Ada', 'Hello Ada'], ['/api/hello?name=Ada', '"hello":"Ada"'], ['/api/hello?name=Ada', '"node":false']]) {
      const got = await get(path);
      if (!got.startsWith('200 ') || !got.includes(want)) throw new Error(`${path} answered ${got.slice(0, 500)}, without ${want}`);
    }
    console.log(`release-verify: ${image} serves the site`);
  } catch (err) {
    throw new Error(`${image}: ${err.message}\n${run('docker', ['logs', id], work, true)}`);
  } finally {
    run('docker', ['rm', '-f', id], work, true);
  }
}

try {
  file('package.json', JSON.stringify({ name: 'krate-verify', private: true, type: 'module' }));
  file('krate.config.ts', "export default { ssr: { apiRuntime: 'opon', ssrRuntime: 'opon', middlewareRuntime: 'opon' } };\n");
  file('src/pages/index.tsx', 'export default function Home() { return <h1>A static page</h1>; }\n');
  file('src/pages/now.tsx', 'export default async function Now({ searchParams }: any) { return <h1>{"Hello " + (await searchParams).name}</h1>; }\n');
  file('src/api/hello.ts', "export function GET(req: Request) { return Response.json({ hello: new URL(req.url).searchParams.get('name'), node: !!globalThis.process?.versions?.node }); }\n");
  const from = wanted === '--local' ? packed() : published;
  run('npm', ['install', '--no-audit', '--no-fund', ...from.install], site);
  run('npx', ['--no', 'krate', 'build'], site);
  mkdirSync(programs);
  run('tar', ['-C', programs, '-xzf', from.musl()], work);
  await serves('debian:stable-slim', join(site, 'node_modules/@krate/core-linux-x64/bin/krate'));
  await serves('alpine:3', join(programs, 'package/bin/krate'));
} catch (err) {
  console.error(`release-verify: ${err.message}`);
  process.exitCode = 1;
} finally {
  // The container's files in the site belong to root.
  run('docker', ['run', '--rm', '-v', `${work}:/work`, 'alpine:3', 'sh', '-c', 'rm -rf /work/*'], undefined, true);
  rmSync(work, { recursive: true, force: true });
}
