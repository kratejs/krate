#!/usr/bin/env node
/**
 * Builds and serves a small site with the Rust compiler, for the platforms
 * whose CI runs only unit tests: paths, the Node sidecar and the bundler
 * behave differently on Windows.
 *
 *   node scripts/rust-site-smoke.mjs target/debug/krate-rs
 *
 * Runs `krate build`, `krate start` and `krate dev` (before the first build
 * and after an edit) and requests a static page, its scripts, a page
 * rendered per request, an API route and a server action. The project's
 * folder has a space in its name and shares code with a folder beside it;
 * on Windows its files end lines with CRLF and the drive letter of the
 * working directory is in lower case, as some terminals pass it. Needs a
 * built packages/runtime.
 */
import { spawn } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..');
const krate = resolve(process.argv[2] || '');
if (!process.argv[2] || !existsSync(krate)) {
  console.error('usage: rust-site-smoke.mjs <krate binary>');
  process.exit(2);
}
if (!existsSync(join(repo, 'packages/runtime/dist/index.js'))) {
  console.error('rust-site-smoke: build packages/runtime first');
  process.exit(2);
}

const files = {
  'package.json': '{"name":"smoke","private":true,"type":"module"}',
  'tsconfig.json': '{"compilerOptions":{"jsx":"preserve","baseUrl":".","paths":{"@/*":["./src/*"],"@shared/*":["../shared/*"]}}}',
  '../shared/name.ts': "export const shared = 'shared code';\n",
  'src/lib/greeting.ts': "export const greeting = 'hello';\n",
  'src/components/Counter.tsx':
    "import { createSignal } from '@krate/runtime';\nimport { greeting } from '@/lib/greeting';\nexport function Counter() {\n  const [n, setN] = createSignal(0);\n  return <button id=\"count\" onClick={() => setN(n() + 1)}>{greeting} {n()}</button>;\n}\n",
  'src/pages/index.tsx':
    "import { Counter } from '../components/Counter';\nimport { shared } from '@shared/name';\nexport default function Home() { return <main><h1>static page</h1><p>{shared}</p><Counter /></main>; }\n",
  'src/pages/now.tsx':
    "import { Counter } from '../components/Counter';\nexport const dynamic = 'force-dynamic';\nexport default async function Now() {\n  const id = await Promise.resolve('note-7');\n  async function save() { 'use server'; return { saved: id }; }\n  return <main><h1>request page</h1><Counter /><form action={save}><button>Save</button></form></main>;\n}\n",
  'src/api/health.ts': "export function GET() { return Response.json({ ok: true }); }\n",
};

const windows = process.platform === 'win32';
const top = mkdtempSync(join(realpathSync.native(tmpdir()), 'krate smoke '));
const dir = join(top, 'app');
const cwd = windows ? dir[0].toLowerCase() + dir.slice(1) : dir;
const put = (rel, text) => {
  mkdirSync(dirname(join(dir, rel)), { recursive: true });
  writeFileSync(join(dir, rel), windows ? text.replaceAll('\n', '\r\n') : text);
};
for (const [rel, text] of Object.entries(files)) put(rel, text);
const runtime = join(dir, 'node_modules/@krate/runtime');
mkdirSync(runtime, { recursive: true });
for (const f of ['dist', 'package.json']) cpSync(join(repo, 'packages/runtime', f), join(runtime, f), { recursive: true });

const freePort = () =>
  new Promise((done, fail) => {
    const s = createServer();
    s.once('error', fail);
    s.listen(0, '127.0.0.1', () => {
      const { port } = s.address();
      s.close(() => done(port));
    });
  });

function run(args) {
  const child = spawn(krate, args, { cwd, env: { ...process.env, NO_COLOR: '1' }, stdio: ['ignore', 'pipe', 'pipe'] });
  const p = { child, log: '', code: undefined };
  child.stdout.on('data', (d) => (p.log += d));
  child.stderr.on('data', (d) => (p.log += d));
  p.done = new Promise((r) => child.on('close', (code) => r((p.code = code))));
  return p;
}

function check(ok, what, p) {
  if (ok) return console.log(`  ok: ${what}`);
  throw new Error(`${what}\n--- output\n${p ? p.log : ''}`);
}

async function get(url, init) {
  const r = await fetch(url, { ...init, signal: AbortSignal.timeout(30_000) });
  return { status: r.status, text: await r.text() };
}

async function serve(command, visit) {
  const port = await freePort();
  const p = run([command, '--port', String(port)]);
  const base = `http://localhost:${port}`;
  try {
    const end = Date.now() + 60_000;
    for (;;) {
      if (p.code !== undefined) throw new Error(`krate ${command} exited with ${p.code}\n${p.log}`);
      if (Date.now() > end) throw new Error(`krate ${command} did not answer\n${p.log}`);
      try {
        await get(`${base}/api/health`);
        break;
      } catch {
        await new Promise((r) => setTimeout(r, 200));
      }
    }
    await visit(base, p);
    check(!/\\\\\?\\|sidecar exited|Could not resolve|Cannot resolve/.test(p.log), `krate ${command} logs no path errors`, p);
  } finally {
    p.child.kill();
    await Promise.race([p.done, new Promise((r) => setTimeout(r, 5000))]);
  }
}

async function pages(base, p) {
  const home = await get(`${base}/`);
  check(home.status === 200 && home.text.includes('static page') && home.text.includes('hello') && home.text.includes('shared code'), `/ answers 200 (${home.status})`, p);
  const scripts = [...home.text.matchAll(/(?:src|href|data-krate-page)="(\/[^"]+\.js)"/g)].map((m) => m[1]);
  check(scripts.length > 0, 'the page has scripts', p);
  for (const s of new Set(scripts)) {
    const r = await get(base + s);
    check(r.status === 200 && !r.text.includes('\\\\?\\'), `${s} is served`, p);
  }
  const health = await get(`${base}/api/health`);
  check(health.status === 200 && JSON.parse(health.text).ok === true, 'the API route answers', p);
  const now = await get(`${base}/now`);
  check(now.status === 200 && now.text.includes('request page'), `/now renders per request (${now.status})`, p);
  const action = now.text.match(/action="([^"]+)"/)?.[1].replaceAll('&amp;', '&');
  check(action, 'the server action has a URL', p);
  const saved = await get(new URL(action, base), {
    method: 'POST',
    headers: { 'content-type': 'application/json', 'x-krate-action': 'fetch', accept: 'application/json', origin: base },
    body: '{"args":[]}',
  });
  check(saved.text.includes('"saved":"note-7"'), `the server action runs (${saved.status})`, p);
}

let failed = false;
try {
  console.log('krate dev');
  await serve('dev', async (base, p) => {
    await pages(base, p);
    put('src/lib/greeting.ts', "export const greeting = 'edited';\n");
    const end = Date.now() + 30_000;
    let home;
    do {
      await new Promise((r) => setTimeout(r, 250));
      home = await get(`${base}/`);
    } while (!home.text.includes('edited') && Date.now() < end);
    check(home.text.includes('edited'), 'an edit reaches the page', p);
    put('src/lib/greeting.ts', files['src/lib/greeting.ts']);
  });
  console.log('krate build');
  const build = run(['build']);
  check((await build.done) === 0, 'krate build succeeds', build);
  console.log('krate start');
  await serve('start', pages);
} catch (e) {
  failed = true;
  console.error(`rust-site-smoke: ${e.message}`);
} finally {
  try {
    rmSync(top, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  } catch {}
}
process.exit(failed ? 1 : 0);
