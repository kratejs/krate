#!/usr/bin/env node
/**
 * Builds, serves, edits and deploys a site with the Rust compiler, the way
 * a project on this platform would: paths, links, line endings, file locks
 * and child processes differ between Windows, macOS and Linux, and unit
 * tests build no site.
 *
 *   node scripts/rust-site-smoke.mjs target/debug/krate-rs
 *
 * The project is an app in a workspace. Its path has a space, a non-ASCII
 * letter, "#" and "%"; it imports a folder beside it by a tsconfig path and
 * a workspace package linked into node_modules. On Windows its files have
 * CRLF line ends and the working directory has a lower-case drive letter,
 * as some terminals pass it.
 *
 * Every check runs, and all failures are listed at the end. Needs a built
 * packages/runtime. KRATE_BROWSER=chromium (or firefox, webkit) also opens
 * the pages in that browser. The Rust API route needs cargo. KRATE_SMOKE_KEEP=1
 * keeps the project.
 */
import { spawn } from 'node:child_process';
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, closeSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync,
  symlinkSync, writeFileSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import { createServer as createHttpServer } from 'node:http';
import { tmpdir } from 'node:os';
import { delimiter, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { arrived, live, patient, routed } from '../crates/krate-bundler/scripts/live.mjs';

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

const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const counter = `import { createSignal } from '@krate/runtime';
import { greeting } from '@/lib/greeting';
import styles from './Counter.module.css';
export function Counter() {
  const [n, setN] = createSignal(0);
  return <button id="count" class={styles.count} onClick={() => setN(n() + 1)}>{greeting} {n()}</button>;
}
`;
// A page that fails until the visitor has the cookie `ok`, and the error page
// of the docs, once below an async layout and once not.
const BROKEN = `import { cookies } from '@krate/runtime/server';
export const dynamic = 'force-dynamic';
export default async function Broken() {
  if (!(await cookies()).get('ok')) throw new Error('private cause');
  return <h1 id="recovered">works again</h1>;
}
`;
const ERROR_PAGE = `'use client';
import { useEffect } from 'react';
export default function Failed({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  useEffect(() => { document.documentElement.dataset.failed = String(error.digest); }, [error]);
  return <section><h1>part failed</h1><p id="message">{error.message}</p><p>Reference: <i id="digest">{error.digest}</i></p><button id="again" onClick={reset}>Try again</button></section>;
}
`;
// A page that fails in the browser, once below an async layout and once not.
const LATE = `'use client';
import { useState } from 'react';
export default function Late() {
  const [n, setN] = useState(0);
  if (n) throw new Error('late failure');
  return <h1 id="late" onClick={() => setN(1)}>late page</h1>;
}
`;
const files = {
  '../../package.json': '{"name":"smoke-workspace","private":true,"workspaces":["apps/*","packages/*"]}',
  '../../pnpm-workspace.yaml': "packages:\n  - 'apps/*'\n  - 'packages/*'\n",
  '../shared/name.ts': "export const shared = 'shared code';\n",
  '../../packages/ui/package.json': '{"name":"@smoke/ui","version":"1.0.0","type":"module","exports":{".":"./src/index.tsx","./ui.css":"./src/ui.css"}}',
  '../../packages/ui/src/index.tsx': "export { Badge } from './badge';\n",
  '../../packages/ui/src/badge.tsx': "export function Badge({ text }: { text: string }) { return <span class=\"badge\">{text}</span>; }\n",
  '../../packages/ui/src/ui.css': "@import './colors.css';\n.badge { padding: 1px; }\n",
  '../../packages/ui/src/colors.css': '.badge { color: rgb(1, 2, 3); }\n',
  'package.json': '{"name":"smoke","private":true,"type":"module","dependencies":{"@smoke/ui":"workspace:*"}}',
  'tsconfig.json': `{
  // Comments and trailing commas are allowed here.
  "compilerOptions": {
    "jsx": "preserve",
    "baseUrl": ".",
    "paths": { "@/*": ["./src/*"], "@shared/*": ["../shared/*"], },
  },
}
`,
  'krate.config.ts': `import { siteName } from './config/site';
export default { site: { url: 'https://example.com', name: siteName }, compress: { gzip: true } };
`,
  'config/site.ts': "export const siteName = 'Smoke Site';\n",
  '.env': 'KRATE_PUBLIC_LABEL=from env\nSECRET_NAME="server only"\n',
  'public/hello.txt': 'public file\n',
  'public/with space.txt': 'spaced file\n',
  'src/styles/global.css': "@import '@smoke/ui/ui.css';\nbody { margin: 0; background: url('../images/dot.png'); }\n",
  'src/lib/greeting.ts': "export const greeting = 'hello';\n",
  'src/components/Counter.module.css': '.count { color: rgb(9, 8, 7); }\n',
  'src/components/Counter.tsx': counter,
  'src/middleware.ts': `export default function middleware(req: Request) {
  if (new URL(req.url).pathname.startsWith('/old')) return Response.redirect(new URL('/about/', req.url), 307);
}
export const config = { matcher: ['/old/:path*'] };
`,
  'src/pages/_layout.tsx': `import '@/styles/global.css';
export default function Layout({ children }: { children: any }) {
  return <><nav><Link href="/about/">About</Link></nav>{children}</>;
}
`,
  'src/pages/index.tsx': `import { Counter } from '../components/Counter';
import { shared } from '@shared/name';
import { Badge } from '@smoke/ui';
import dot from '../images/dot.png';
export const metadata = { title: 'Home page' };
export default function Home() {
  return <main><h1>static page</h1><p>{shared}</p><p>{import.meta.env.KRATE_PUBLIC_LABEL}</p><Badge text="workspace badge" /><img id="dot" src={typeof dot === 'string' ? dot : dot.src} alt="" /><Counter /></main>;
}
`,
  'src/pages/area/_layout.tsx': `import { cookies, headers } from '@krate/runtime/server';
export default async function Area({ children }: { children: any }) {
  if ((await cookies()).get('nolayout')) throw new Error('private cause');
  return <section><p>visitor {(await headers()).get('x-visitor')}</p>{children}</section>;
}
`,
  'src/pages/area/broken.tsx': BROKEN,
  'src/pages/area/404.tsx': "export default function None() { return <h1>nothing in this area</h1>; }\n",
  'src/pages/area/error.tsx': ERROR_PAGE,
  'src/pages/area/late.tsx': LATE,
  'src/pages/plain/late.tsx': LATE,
  'src/pages/plain/broken.tsx': BROKEN,
  'src/pages/plain/error.tsx': ERROR_PAGE,
  'src/pages/about.tsx': "export default function About() { return <main><h1>about page</h1></main>; }\n",
  'src/pages/guide/intro.md': '---\ntitle: Intro guide\n---\n\n# Intro guide\n\nSome **bold** text.\n\n```ts\nconst answer = 42;\n```\n',
  'src/pages/posts/[slug].tsx': `import fs from 'node:fs';
import path from 'node:path';
export function generateStaticParams() {
  return fs.readdirSync(path.join(process.cwd(), 'posts')).map((f) => ({ slug: f.replace(/\\.txt$/, '') }));
}
export default async function Post({ params }: any) {
  const { slug } = await params;
  const text = fs.readFileSync(path.join(process.cwd(), 'posts', slug + '.txt'), 'utf8').trim();
  return <article><h1>post {slug}</h1><p>{text}</p></article>;
}
`,
  'posts/first.txt': 'first text\n',
  'posts/second.txt': 'second text\n',
  'src/pages/files/[...path].tsx': `export const dynamic = 'force-dynamic';
export default async function Files({ params }: any) { const { path } = await params; return <main><h1>files {path}</h1></main>; }
`,
  'src/pages/(group)/grouped.tsx': "export default function Grouped() { return <main><h1>grouped page</h1></main>; }\n",
  'src/pages/now.tsx': `import { Counter } from '../components/Counter';
import { save, stamp } from '../actions/save';
export const dynamic = 'force-dynamic';
export default async function Now() {
  const id = await Promise.resolve('note-7');
  async function keep() { 'use server'; return { saved: id, secret: typeof process.env.SECRET_NAME }; }
  return <main><h1>request page</h1><p>{await stamp(new Map([[id, 1]]))}</p><Counter /><form id="inline" action={keep}><button>Keep</button></form><form id="module" action={save}><input name="name" value="ada" /><button>Save</button></form></main>;
}
`,
  'src/actions/save.ts': "'use server';\nexport async function save(form: FormData) { return { name: String(form.get('name')) }; }\nexport async function stamp(ids: Map<string, number>) { return [...ids.keys()] + ' stamped'; }\n",
  'src/pages/stream.tsx': `import { Suspense } from '@krate/runtime';
export const dynamic = 'force-dynamic';
async function Late() { await new Promise((r) => setTimeout(r, 20)); return <p>late part</p>; }
export default function Stream() { return <main><h1>stream page</h1><Suspense fallback={<p>waiting</p>}><Late /></Suspense></main>; }
`,
  'src/pages/robots.ts': "export default function robots() { return { rules: { userAgent: '*', allow: '/' } }; }\n",
  'src/pages/sitemap.ts': "export default function sitemap() { return [{ url: 'https://example.com/' }]; }\n",
  'src/api/health.ts': "export function GET() { return Response.json({ ok: true }); }\n",
  'src/api/items/[id].ts': `import { shared } from '@shared/name';
export async function GET(_req: Request, { params }: any) { const { id } = await params; return Response.json({ id, shared }); }
export async function POST(req: Request) { return Response.json(await req.json(), { status: 201 }); }
`,
  // Compiled with this machine's cargo and run beside the server.
  'src/api/_state.rs': `pub struct State { pub name: String }
pub async fn init() -> krate::Result<State> { Ok(State { name: std::env::var("SECRET_NAME")? }) }
`,
  'src/api/rust/[id].rs': `use krate::prelude::*;
pub async fn GET(req: Request) -> Result<Json<serde_json::Value>> {
    let state = krate::state::<crate::_state::State>();
    Ok(Json(json!({ "id": req.param::<String>("id")?, "state": state.name, "dir": std::env::current_dir()?.join("package.json").is_file() })))
}
pub async fn POST(req: Request) -> Result<(u16, Json<serde_json::Value>)> { Ok((201, Json(req.json().await?))) }
`,
};

const windows = process.platform === 'win32';
const top = mkdtempSync(join(realpathSync.native(tmpdir()), 'krate smoké #1 50% '));
const dir = join(top, 'apps', 'web');
const cwd = windows ? dir[0].toLowerCase() + dir.slice(1) : dir;
// Saved as editors do: a new file renamed over the old one.
function put(rel, text) {
  const file = join(dir, rel);
  mkdirSync(dirname(file), { recursive: true });
  if (typeof text === 'string' && windows) text = text.replaceAll('\n', '\r\n');
  if (!existsSync(file)) return writeFileSync(file, text);
  writeFileSync(`${file}.tmp`, text);
  for (let i = 0; ; i++) {
    try {
      return renameSync(`${file}.tmp`, file);
    } catch (e) {
      if (i > 20) throw e;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
    }
  }
}
for (const [rel, text] of Object.entries(files)) put(rel, text);
put('src/images/dot.png', PNG);
const modules = join(dir, 'node_modules');
mkdirSync(join(modules, '@krate/runtime'), { recursive: true });
mkdirSync(join(modules, '@smoke'));
// Not cpSync: Node's own copy of a directory garbles a non-ASCII target path on Windows.
function copy(from, to) {
  if (!statSync(from).isDirectory()) return writeFileSync(to, readFileSync(from));
  mkdirSync(to, { recursive: true });
  for (const name of readdirSync(from)) copy(join(from, name), join(to, name));
}
for (const f of ['dist', 'package.json']) copy(join(repo, 'packages/runtime', f), join(modules, '@krate/runtime', f));
symlinkSync(join(top, 'packages/ui'), join(modules, '@smoke/ui'), 'junction');

// The longest wait for what has to happen, and for a compiler: a slow machine is
// no failure.
const LIMIT = 180_000;
const COMPILE = 900_000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const failures = [];
function check(ok, what, detail = '') {
  console.log(`  ${ok ? 'ok' : 'FAILED'}: ${what}`);
  if (!ok) failures.push(`${what}${detail ? `\n${String(detail).trim().split('\n').slice(-25).map((l) => `      ${l.slice(0, 300)}`).join('\n')}` : ''}`);
  return ok;
}
async function section(name, run) {
  console.log(name);
  try {
    await run();
  } catch (e) {
    check(false, `${name}: ${e.message.split('\n')[0]}`, e.message.split('\n').slice(1).join('\n') || e.stack);
  }
}

function run(command, args, env) {
  // Nothing here turns colours off: krate has to see that this is a pipe.
  const { NO_COLOR: _none, FORCE_COLOR: _forced, ...inherited } = process.env;
  const child = spawn(command, args, { cwd, env: { ...inherited, ...env }, stdio: ['ignore', 'pipe', 'pipe'] });
  const p = { child, log: '', code: undefined };
  child.stdout.on('data', (d) => (p.log += d));
  child.stderr.on('data', (d) => (p.log += d));
  p.done = new Promise((r) => {
    child.on('error', (e) => {
      p.log += e.message;
      r((p.code = -1));
    });
    child.on('close', (code) => r((p.code = code ?? -1)));
  });
  return p;
}

async function cli(args, ok = 0, env = {}) {
  const p = run(krate, args, env);
  const late = setTimeout(() => p.child.kill(), COMPILE);
  await p.done;
  clearTimeout(late);
  check(p.code === ok, `krate ${args.join(' ')} exits with ${ok} (${p.code})`, p.log);
  if (p.log.includes('\x1B')) check(false, `krate ${args.join(' ')} writes no control sequences to a pipe`, JSON.stringify(p.log));
  return p.log;
}

async function get(url, init) {
  const r = await fetch(url, { redirect: 'manual', ...init, signal: AbortSignal.timeout(init?.wait ?? LIMIT) });
  return { status: r.status, text: await r.text(), headers: r.headers };
}

// What a path that lost its form on the way to a tool looks like.
const PATH_ERRORS = /\\\\\?\\|sidecar exited|[Cc]ould not resolve|Cannot resolve|Cannot find (?:module|package)|ERR_[A-Z_]+|ENOENT|EPERM|EBUSY|EISDIR|panicked/;

// The server takes any free port and prints which.
const ADDRESS = /(?:Local: | at |listening on )http:\/\/[\w.[\]:]*:(\d+)[/\s]/;

async function serve(name, command, args, env, visit) {
  const p = run(command, args, env);
  try {
    const end = Date.now() + COMPILE;
    let base;
    for (;;) {
      if (p.code !== undefined) throw new Error(`${name} exited with ${p.code}\n${p.log}`);
      if (Date.now() > end) throw new Error(`${name} did not answer\n${p.log}`);
      const port = ADDRESS.exec(p.log)?.[1];
      if (port) {
        base = `http://localhost:${port}`;
        break;
      }
      await sleep(50);
    }
    await visit(base, p);
    const bad = p.log.split('\n').filter((l) => PATH_ERRORS.test(l) && !p.expected?.test(l));
    check(!bad.length, `${name} logs no path or file errors`, bad.join('\n'));
    check(p.code === undefined, `${name} is still running`, p.log);
    check(!p.log.includes('\x1B'), `${name} writes no control sequences to a pipe`, JSON.stringify(p.log));
  } finally {
    p.child.kill();
    await Promise.race([p.done, sleep(LIMIT)]);
  }
}

const krateServe = (command, visit) => serve(`krate ${command}`, krate, [command, '--port', '0'], {}, visit);

async function has(base, path, texts, p, status = 200, init) {
  const r = await get(base + path, init);
  const missing = [].concat(texts).filter((t) => !r.text.includes(t));
  check(r.status === status && !missing.length, `${path} answers ${status} (${r.status})${missing.length ? `, without ${JSON.stringify(missing)}` : ''}`, `${r.text.replace(/<(script|style)[\s\S]*?<\/\1>|<[^>]+>/g, ' ').replace(/\s+/g, ' ').slice(0, 800)}\n${p.log}`);
  return r;
}

/** Not-found and error pages: under an async layout they know the visitor; the error page names the failure as the log does. */
async function statusPages(base, p, dev = false) {
  const ann = { 'x-visitor': 'ann' };
  await has(base, '/area/none/', ['visitor ann', 'nothing in this area'], p, 404, { headers: ann });
  for (const [path, headers, inLayout] of [['/area/broken/', ann, true], ['/area/broken/', { ...ann, cookie: 'nolayout=1' }, false], ['/plain/broken/', ann, false]]) {
    const r = await has(base, path, ['part failed', 'Try again'], p, 500, { headers });
    const digest = digestIn(r.text);
    check(digest && p.log.includes(digest), `the digest of ${path} is in the log (${digest})`, `${r.text.slice(-1500)}\n${p.log.slice(-1500)}`);
    check(r.text.includes('visitor ann') === inLayout, `${path} is ${inLayout ? 'in' : 'without'} its layout`, r.text.slice(-1500));
    // Only `krate dev` may show the cause.
    if (!dev) check(r.text.includes('Internal Server Error') && !r.text.includes('private cause'), `${path} does not show the cause`, r.text.slice(-1500));
  }
}

const digestIn = (html) => /id="digest"[^>]*>(?:<!--[^>]*-->)?([0-9a-f]{10})</.exec(html)?.[1];

/** error.tsx in place of a page that throws in the browser, until its reset. */
async function caughtInBrowser(name, base, path) {
  const what = `${name}: the error page in ${path}`;
  const page = patient(await browser.newPage());
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  try {
    await page.goto(base + path);
    await live(page);
    const fail = () => page.waitForFunction(() => {
      document.querySelector('#late')?.click();
      return document.querySelector('#again');
    });
    await fail();
    const seen = await page.evaluate(() => [document.querySelector('#message').textContent, document.querySelector('#digest').textContent, !document.querySelector('#late')]);
    check(JSON.stringify(seen) === '["late failure","",true]', `${what} replaces it`, JSON.stringify(seen));
    check(!errors.length, `${what} has no script errors`, errors.join('\n'));
    // Under an async layout this loads the page again, and WebKit reports the
    // imports that cuts off, on the page it leaves.
    page.once('framenavigated', () => (errors.length = 0));
    await page.evaluate(() => document.querySelector('#again').click());
    await page.waitForSelector('#late');
    await fail();
    check(!errors.length, `${what} goes and comes back`, errors.join('\n'));
  } catch (e) {
    check(false, `${what}: ${e.message.split('\n')[0]}`, `${errors.join('\n')}\n${await page.content().catch(() => '')}`.slice(0, 2500));
  }
  await page.close();
}

/** The error pages after hydration, and their "Try again". */
async function errorPagesInBrowser(name, base) {
  await Promise.all(['/area/late/', '/plain/late/'].map((path) => caughtInBrowser(name, base, path)));
  await Promise.all([['/area/broken/', false], ['/area/broken/', true], ['/plain/broken/', false]].map(async ([path, nolayout]) => {
    const what = `${name}: the error page of ${path}${nolayout ? ' without its layout' : ''}`;
    const context = await browser.newContext();
    const page = patient(await context.newPage());
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    try {
      if (nolayout) await context.addCookies([{ name: 'nolayout', value: '1', url: base }]);
      const res = await page.goto(base + path);
      await page.waitForFunction(() => document.documentElement.dataset.failed);
      const sent = digestIn(await res.text());
      // oxlint-disable-next-line unicorn/prefer-dom-node-text-content -- the text a visitor sees
      const seen = await page.evaluate(() => [document.body.innerText, document.querySelector('#digest').textContent, document.documentElement.dataset.failed, document.querySelector('#message').textContent]);
      check(seen[0].includes('part failed') && seen[0].includes('Try again') && seen[3] && sent && seen[1] === sent && seen[2] === sent, `${what} shows its text and digest`, JSON.stringify([sent, seen]));
      await context.clearCookies();
      await context.addCookies([{ name: 'ok', value: '1', url: base }]);
      check(!errors.length, `${what} has no script errors`, errors.join('\n'));
      // WebKit reports the imports a reload cuts off, on the page it leaves.
      page.once('framenavigated', () => (errors.length = 0));
      await page.evaluate(() => document.querySelector('#again').click());
      await page.waitForSelector('#recovered');
      await page.waitForLoadState('networkidle');
      check(!errors.length, `${what} loads the page again`, errors.join('\n'));
    } catch (e) {
      check(false, `${what}: ${e.message.split('\n')[0]}`, `${errors.join('\n')}\n${await page.content().catch(() => '')}`.slice(0, 2500));
    }
    await context.close();
  }));
}

async function pages(base, p, dev = false) {
  const home = await has(base, '/', ['static page', 'hello', 'shared code', 'workspace badge', 'from env', '<title>Home page'], p);
  const urls = new Set([...home.text.matchAll(/(?:src|href|data-krate-page)="(\/[^"]+\.(?:js|css|png))"/g)].map((m) => m[1]));
  check([...urls].some((u) => u.endsWith('.js')) && [...urls].some((u) => u.endsWith('.png')), 'the page links scripts and its image', [...urls].join('\n'));
  let css = [...home.text.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1]).join('\n');
  const broken = [];
  for (const u of urls) {
    const r = await get(base + u);
    if (r.status !== 200 || r.text.includes('\\\\?\\') || r.text.includes('file:///')) broken.push(`${r.status} ${u}`);
    if (u.endsWith('.css')) css += r.text;
  }
  check(!broken.length, `the ${urls.size} files the page links are served`, broken.join('\n'));
  const flat = css.replace(/\s+/g, '');
  check(/rgb\(1,2,3\)|#010203/.test(flat), 'the workspace package stylesheet and its @import are included', css.slice(0, 1500));
  check(/rgb\(9,8,7\)|#090807/.test(flat), 'the CSS module is included', css.slice(0, 1500));
  const image = flat.match(/url\(["']?([^"')]+\.png)/)?.[1];
  check(image && (image.startsWith('data:') || (await get(new URL(image, `${base}/assets/x.css`))).status === 200), `the stylesheet's image is served (${image})`, css.slice(0, 1500));
  await has(base, '/about/', 'about page', p);
  await has(base, '/guide/intro/', ['Intro guide', '<strong>bold</strong>', 'answer'], p);
  await has(base, '/posts/first/', ['post first', 'first text'], p);
  await has(base, '/posts/second/', ['post second', 'second text'], p);
  await has(base, '/grouped/', 'grouped page', p);
  await has(base, '/files/a/b%20c/', 'files a/b c', p);
  await has(base, '/stream/', ['stream page', 'late part'], p);
  await has(base, '/robots.txt', 'Allow: /', p);
  await has(base, '/sitemap.xml', 'https://example.com/', p);
  await has(base, '/hello.txt', 'public file', p);
  await has(base, '/with%20space.txt', 'spaced file', p);
  await has(base, '/missing/page/', '', p, 404);
  await statusPages(base, p, dev);
  for (const evil of ['/..%5c..%5cpackage.json', '/%2e%2e/%2e%2e/package.json', '/C:/Windows/win.ini', '/.krate/manifest.json', '/hello.txt::$DATA', '/hello.txt.', '/KRATE~1/manifest.json']) {
    let r = await get(base + evil);
    // The slash a page URL ends with is added first.
    if (r.status === 301) r = await get(new URL(r.headers.get('location'), base + evil).href);
    check(r.status >= 400 && !r.text.includes('smoke-workspace'), `${evil} is refused (${r.status})`, r.text.slice(0, 200));
  }
  await has(base, '/api/health', '"ok":true', p);
  await has(base, '/api/items/42', ['"id":"42"', 'shared code'], p);
  await has(base, '/api/items/%C3%A9%20%25', '"id":"é %"', p);
  const posted = await get(`${base}/api/items/1`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: '{"a":[1]}' });
  check(posted.status === 201 && posted.text === '{"a":[1]}', `an API route reads a body (${posted.status})`, posted.text);
  // In krate dev the first request waits while cargo compiles the crates.
  const rust = await get(`${base}/api/rust/%C3%A9%20%25`, { wait: COMPILE });
  check(rust.status === 200 && rust.text === '{"dir":true,"id":"é %","state":"server only"}', `a Rust API route answers (${rust.status})`, `${rust.text}\n${p.log}`);
  const sent = await get(`${base}/api/rust/1`, { method: 'POST', body: '{"a":[1]}' });
  check(sent.status === 201 && sent.text === '{"a":[1]}', `a Rust API route reads a body (${sent.status})`, sent.text);
  const refused = await get(`${base}/api/rust/1`, { method: 'PUT' });
  check(refused.status === 405 && refused.headers.get('allow') === 'GET, HEAD, POST, OPTIONS', `a method it does not have is refused (${refused.status} ${refused.headers.get('allow')})`, refused.text);
  const moved = await get(`${base}/old/link`);
  check(moved.status === 307 && /\/about\/$/.test(moved.headers.get('location') || ''), `middleware redirects (${moved.status} ${moved.headers.get('location')})`, p.log);
  const now = await has(base, '/now/', ['request page', 'note-7 stamped'], p);
  const action = (id) => now.text.match(new RegExp(`<form[^>]*id="${id}"[^>]*>`))?.[0].match(/action="([^"]+)"/)?.[1].replaceAll('&amp;', '&');
  const headers = { 'x-krate-action': 'fetch', accept: 'application/json', origin: base };
  if (check(action('inline') && action('module'), 'the server actions have URLs', now.text.slice(0, 2000))) {
    const kept = await get(new URL(action('inline'), base), { method: 'POST', headers: { ...headers, 'content-type': 'application/json' }, body: '{"args":[]}' });
    check(kept.text.includes('"saved":"note-7"') && kept.text.includes('"secret":"string"'), `an inline server action runs (${kept.status})`, `${kept.text}\n${p.log}`);
    const form = new FormData();
    form.set('name', 'ada');
    const saved = await get(new URL(action('module'), base), { method: 'POST', headers, body: form });
    check(saved.text.includes('ada'), `a server action reads a form (${saved.status})`, `${saved.text}\n${p.log}`);
  }
  const many = await Promise.all(Array.from({ length: 24 }, (_, i) => get(`${base}${['/', '/now/', '/api/health', '/stream/'][i % 4]}`)));
  check(many.every((r) => r.status === 200), 'requests in parallel all answer', many.map((r) => r.status).join(' '));
}

let browser;
async function inBrowser(base, live) {
  const name = (process.env.KRATE_BROWSER || '').split(',')[0].trim();
  if (!name) return;
  browser ||= await createRequire(join(repo, 'package.json'))('playwright')[name].launch();
  const page = patient(await browser.newPage());
  const errors = [];
  // WebKit reports the imports and fetches a navigation or reload cancels, also
  // when their failure is handled. A script that really fails shows as a bad
  // response, or as a counter that does not count.
  const own = base.replace(/^https?:/, '');
  const cancelled = (m) => name === 'webkit'
    && (/Importing a module script failed/.test(m) || (m.includes(own.slice(1)) && m.endsWith('due to access control checks.')));
  page.on('pageerror', (e) => cancelled(e.message) || errors.push(e.message));
  page.on('response', (r) => r.status() >= 400 && errors.push(`${r.status()} ${r.url()}`));
  try {
    for (const path of ['/', '/now/']) {
      await page.goto(base + path);
      await page.waitForFunction(() => {
        const b = document.querySelector('#count');
        b?.click();
        return b && !b.textContent.endsWith(' 0');
      });
      check(true, `${name}: the counter on ${path} works`);
    }
    await page.goto(`${base}/`);
    await routed(page);
    await page.click('nav a');
    await page.waitForFunction(() => document.querySelector('h1')?.textContent === 'about page');
    await arrived(page);
    check(true, `${name}: a link navigates`);
    if (live) {
      put('src/pages/about.tsx', files['src/pages/about.tsx'].replace('about page', 'about edited'));
      await page.waitForFunction(() => document.querySelector('h1')?.textContent === 'about edited');
      check(true, `${name}: an open page follows an edit`);
      put('src/pages/about.tsx', files['src/pages/about.tsx']);
      await page.waitForFunction(() => document.querySelector('h1')?.textContent === 'about page');
    }
  } catch (e) {
    check(false, `${name}: ${e.message.split('\n')[0]}`, `${page.url()}\n${await page.content().catch(() => '')}`.slice(0, 1500));
  }
  check(!errors.length, `${name}: no page errors`, [...new Set(errors)].join('\n'));
  await page.close();
  await errorPagesInBrowser(name, base);
}

async function until(base, path, test, what, p, wait = LIMIT) {
  const end = Date.now() + wait;
  let r;
  do {
    r = await get(base + path).catch((e) => ({ status: 0, text: e.message }));
    if (test(r)) return check(true, what);
    await sleep(200);
  } while (Date.now() < end);
  return check(false, `${what} (${r.status})`, `${r.text.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').slice(0, 500)}\n${p.log}`);
}

function tree(root) {
  const out = {};
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const f = join(d, e.name);
      if (e.isDirectory()) walk(f);
      else out[relative(root, f).replaceAll('\\', '/')] = statSync(f).size;
    }
  };
  walk(root);
  return out;
}

const dist = join(dir, 'dist');
await section('krate dev, before any build', () =>
  krateServe('dev', async (base, p) => {
    await pages(base, p, true);
    await inBrowser(base, true);
  }));

await section('krate dev, edits', () =>
  krateServe('dev', async (base, p) => {
    p.expected = /broken|nowhere|gone/;
    await has(base, '/', 'hello', p);
    put('src/lib/greeting.ts', "export const greeting = 'edited';\n");
    await until(base, '/', (r) => r.text.includes('edited'), 'an edit of an imported module reaches the page', p);
    put('src/lib/greeting.ts', files['src/lib/greeting.ts']);
    put('../shared/name.ts', "export const shared = 'shared edited';\n");
    await until(base, '/', (r) => r.text.includes('shared edited'), 'an edit outside the app folder reaches the page', p);
    put('../shared/name.ts', files['../shared/name.ts']);
    put('../../packages/ui/src/badge.tsx', files['../../packages/ui/src/badge.tsx'].replace('{text}<', '{text}!<'));
    await until(base, '/', (r) => r.text.includes('workspace badge!'), 'an edit of the linked package reaches the page', p);
    put('../../packages/ui/src/badge.tsx', files['../../packages/ui/src/badge.tsx']);
    put('src/pages/fresh.tsx', "export default function Fresh() { return <h1>fresh page</h1>; }\n");
    await until(base, '/fresh/', (r) => r.status === 200 && r.text.includes('fresh page'), 'a new page is served', p);
    rmSync(join(dir, 'src/pages/fresh.tsx'));
    await until(base, '/fresh/', (r) => r.status === 404, 'a removed page is gone', p);
    put('src/pages/about.tsx', "import { broken } from './nowhere';\nexport default function About() { return <h1>{broken}</h1>; }\n");
    await until(base, '/about/', (r) => r.status === 500 && r.text.includes('nowhere'), 'a broken page shows its error', p);
    put('src/pages/about.tsx', files['src/pages/about.tsx']);
    await until(base, '/about/', (r) => r.status === 200 && r.text.includes('about page'), 'the repaired page is served', p);
    put('src/api/health.ts', "export function GET() { return Response.json({ ok: 'edited' }); }\n");
    await until(base, '/api/health', (r) => r.text.includes('edited'), 'an API route follows an edit', p);
    put('src/api/health.ts', files['src/api/health.ts']);
    // Each compile replaces a program that runs, which Windows does not allow.
    const route = files['src/api/rust/[id].rs'];
    const quick = (state) => `pub fn GET() -> &'static str { "${state}" }\n`;
    put('src/api/rust/quick.rs', quick('first'));
    await until(base, '/api/rust/quick', (r) => r.text === 'first', 'a new Rust API route is served', p, COMPILE);
    put('src/api/rust/quick.rs', quick('second'));
    await until(base, '/api/rust/quick', (r) => r.text === 'second', 'a Rust API route follows an edit', p, COMPILE);
    put('src/api/rust/quick.rs', 'pub fn GET() -> u32 { "wrong" }\n');
    await until(base, '/__krate/state', (r) => /quick\.rs:1:\d+: mismatched types/.test(r.text), 'a Rust error is reported with its file and line', p, COMPILE);
    await has(base, '/api/rust/quick', 'second', p);
    rmSync(join(dir, 'src/api/rust/quick.rs'));
    put('src/api/rust/[id].rs', route);
    await until(base, '/api/rust/quick', (r) => r.text.includes('"id":"quick"'), 'a removed Rust API route is gone', p, COMPILE);
    put('src/pages/guide/intro.md', files['src/pages/guide/intro.md'].replaceAll('Intro guide', 'Edited guide'));
    await until(base, '/guide/intro/', (r) => r.text.includes('Edited guide'), 'a Markdown page follows an edit', p);
    put('src/pages/guide/intro.md', files['src/pages/guide/intro.md']);
    for (let i = 0; i < 15; i++) {
      put('src/lib/greeting.ts', `export const greeting = 'save-${i}';\n`);
      await sleep(25);
    }
    await until(base, '/', (r) => r.text.includes('save-14'), 'the last of many quick saves is served', p);
    put('src/lib/greeting.ts', files['src/lib/greeting.ts']);
    await until(base, '/', (r) => r.text.includes('hello'), 'and the file as it was again', p);
    // What dev prints without a terminal: a line with the time per event.
    const events = p.log.split(/\r?\n/).filter((l) => /^ {2}\d\d:\d\d:\d\d {2}\S /.test(l));
    const lines = events.join('\n');
    check(/ \/ +ssg +\d/.test(lines) && lines.includes('/about fixed') && lines.includes('greeting.ts'), 'dev prints a line for each page and edit', p.log);
    check(/ Rust API +\d+ routes? /.test(lines) && / Rust API +restarted, 2 routes /.test(lines) && / Rust API +failed /.test(lines) && / Rust API fixed +1 route /.test(lines), 'and for each compile of the Rust API routes', p.log);
    check(!/\S {2}(?:x|\u00D7)\d+$/m.test(lines) && !p.log.includes('press o'), 'without a terminal there are no counts and no keys', p.log);
  }));

let first;
await section('krate build', async () => {
  const plain = await cli(['build']);
  check(/ {2}Done! \d+ pages \(built in /.test(plain) && !plain.includes('Total gzip'), 'build prints the page count and no size table', plain);
  first = tree(dist);
  const odd = Object.keys(first).filter((f) => /[\\:]|%5c/i.test(f));
  check(Object.keys(first).length > 20 && !odd.length, `the output has ${Object.keys(first).length} files with portable names`, odd.join('\n'));
  const leaks = Object.keys(first).filter((f) => /\.(html|js|css|json|xml)$/.test(f) && !f.startsWith('.krate/') && readFileSync(join(dist, f), 'utf8').includes(windows ? top.split('\\').at(-1) : top));
  check(!leaks.length, 'no published file has a path of this machine', leaks.join('\n'));
  const table = await cli(['build', '--table']);
  check(table.includes('Total gzip  vs last') && table.includes('total shipped = '), 'build --table compares the sizes with the last build', table);
  const again = tree(dist);
  const differ = [...new Set([...Object.keys(first), ...Object.keys(again)])].filter((f) => !f.startsWith('.krate/') && first[f] !== again[f]);
  check(!differ.length, 'a second build gives the same files', differ.join('\n'));
});

await section('krate start', () =>
  krateServe('start', async (base, p) => {
    await pages(base, p);
    await inBrowser(base, false);
    // The server has files of dist open while a build replaces it, as does
    // an editor or a virus scanner.
    const held = openSync(join(dist, 'index.html'), 'r');
    put('src/lib/greeting.ts', "export const greeting = 'rebuilt';\n");
    await cli(['build']);
    closeSync(held);
    check(readFileSync(join(dist, 'index.html'), 'utf8').includes('rebuilt'), 'a build while the site is served replaces it');
    put('src/lib/greeting.ts', files['src/lib/greeting.ts']);
    await cli(['build']);
  }));

await section('other commands', async () => {
  const site = JSON.parse((await cli(['inspect', '--json'])).replace(/^[^{]*/, ''));
  const text = JSON.stringify(site);
  check(text.includes('"route":"/api/rust/[id]","source":"src/api/rust/[id].rs","language":"rust","methods":["GET","POST"]'), 'inspect lists the Rust API route', JSON.stringify(site.api));
  check(text.includes('/posts/first') && !/\\\\/.test(text), 'inspect lists the routes, with "/" in its paths', text.slice(0, 1500));
  await cli(['check']);
  await cli(['doctor']);
  await cli(['config']);
});

await section('krate build --watch', async () => {
  const p = run(krate, ['build', '--watch']);
  const page = (rel) => (existsSync(join(dist, rel)) ? readFileSync(join(dist, rel), 'utf8') : '');
  const waitFor = async (test, what) => {
    const end = Date.now() + LIMIT;
    while (!test() && p.code === undefined && Date.now() < end) await sleep(100);
    check(test(), what, p.log);
  };
  try {
    await waitFor(() => p.log.includes('watching for changes'), 'the first build finishes');
    put('src/lib/greeting.ts', "export const greeting = 'watched';\n");
    await waitFor(() => page('index.html').includes('watched'), 'an edit is built');
    put('../shared/name.ts', "export const shared = 'shared watched';\n");
    await waitFor(() => page('index.html').includes('shared watched'), 'an edit outside the app folder is built');
    put('src/lib/greeting.ts', files['src/lib/greeting.ts']);
    put('../shared/name.ts', files['../shared/name.ts']);
    await waitFor(() => page('index.html').includes('hello') && page('index.html').includes('shared code'), 'and the files as they were');
    await sleep(1500);
    const builds = p.log.split('  Building ').length;
    await sleep(1500);
    check(p.log.split('  Building ').length === builds, 'a build does not start another one', p.log);
  } finally {
    p.child.kill();
    await Promise.race([p.done, sleep(8000)]);
  }
});

await section('types, typecheck, upgrade and plugin', async () => {
  for (const f of ['src/krate-env.d.ts', '.krate/types']) rmSync(join(dir, f), { recursive: true, force: true });
  await cli(['types']);
  const routes = readFileSync(join(dir, '.krate/types/routes.d.ts'), 'utf8');
  check(routes.includes('`/posts/$' + '{string}`') && routes.includes('"src/pages/(group)/grouped.tsx"') && !routes.includes('\\'), 'types lists the routes, with "/" in its paths', routes);
  check(readFileSync(join(dir, 'src/krate-env.d.ts'), 'utf8').includes('"../.krate/types/routes.js"'), 'types writes src/krate-env.d.ts');

  // The TypeScript of this repository, on the declarations and a page that
  // uses them: the smoke project itself is not written to be type-checked.
  const typescript = ['typescript', 'typescript7'].map((n) => join(repo, 'node_modules', n)).find(existsSync);
  if (check(typescript, 'the repository has TypeScript')) {
    symlinkSync(realpathSync(typescript), join(modules, 'typescript'), 'junction');
    const config = readFileSync(join(dir, 'tsconfig.json'));
    put('src/typed.ts', "import type { Route, RouteParams } from '../.krate/types/routes.js';\nexport const about: Route = '/about';\nexport const post: RouteParams['/posts/[slug]'] = { slug: 'first' };\n");
    put('tsconfig.json', '{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","types":[]},"files":["src/krate-env.d.ts","src/typed.ts"]}');
    check((await cli(['typecheck'])).includes('No type errors'), 'the declarations type-check');
    put('src/typed.ts', "import type { Route } from '../.krate/types/routes.js';\nexport const about: Route = '/abuot';\n");
    const wrong = await cli(['typecheck'], 1);
    check(/src\/typed\.ts\(2,14\): error TS(2322|2820): Type .*abuot/.test(wrong), 'typecheck reports a link to no page', wrong);
    writeFileSync(join(dir, 'tsconfig.json'), config);
    rmSync(join(dir, 'src/typed.ts'));
  }

  // A package manager as npm installs them (a .cmd file on Windows) and a
  // registry on this machine.
  const bin = join(top, 'bin dir');
  mkdirSync(bin);
  // For @krate/core it does what npm does: the package folder is moved aside,
  // written again and the old one deleted.
  writeFileSync(join(bin, 'fake.cjs'), `const fs = require('fs');
const args = process.argv.slice(2);
fs.appendFileSync(process.env.FAKE_PM_LOG, args.join(' ') + '\\n');
const pkg = process.env.FAKE_PM_REPLACES;
if (pkg) {
  const old = pkg + '-old';
  fs.renameSync(pkg, old);
  if (process.env.FAKE_PM_FAILS) {
    fs.renameSync(old, pkg);
    process.exit(3);
  }
  fs.mkdirSync(pkg + '/bin', { recursive: true });
  for (const f of fs.readdirSync(old + '/bin')) fs.writeFileSync(pkg + '/bin/' + f, 'new');
  fs.rmSync(old, { recursive: true });
}
`);
  writeFileSync(join(bin, 'yarn'), '#!/bin/sh\nexec node "$(dirname "$0")/fake.cjs" "$@"\n', { mode: 0o755 });
  if (windows) writeFileSync(join(bin, 'yarn.cmd'), '@node "%~dp0fake.cjs" %*\r\n');
  const log = join(top, 'pm.log');
  const registry = createHttpServer((req, res) => res.end(JSON.stringify({ version: '9.9.9', url: req.url })));
  await new Promise((r) => registry.listen(0, '127.0.0.1', r));
  const pathKey = Object.keys(process.env).find((k) => k.toUpperCase() === 'PATH');
  const env = {
    [pathKey]: `${bin}${delimiter}${process.env[pathKey]}`,
    FAKE_PM_LOG: log,
    npm_config_registry: `http://127.0.0.1:${registry.address().port}`,
  };
  const manifest = files['package.json'].replace('"type"', '"packageManager":"yarn@1.22.22","type"').replace('"dependencies":{', '"dependencies":{"@krate/runtime":"0.1.0",');
  put('package.json', manifest);
  const plan = await cli(['upgrade', '--dry-run'], 0, env);
  check(plan.includes('latest resolves to v9.9.9') && !existsSync(log), 'upgrade --dry-run plans the latest version', plan);
  await cli(['upgrade'], 0, env);
  await cli(['plugin', 'add', '@smoke/krate-plugin@^1.0.0'], 0, env);
  const calls = existsSync(log) ? readFileSync(log, 'utf8') : '';
  check(calls === 'add @krate/runtime@9.9.9\nadd @smoke/krate-plugin@^1.0.0\n', 'upgrade and plugin add run the package manager', calls);

  // krate from node_modules replaces its own package. Windows does not let
  // the file of a running program be replaced.
  const pkg = join(modules, `@krate/core-${process.platform}-${process.arch}`);
  const own = join(pkg, 'bin', windows ? 'krate.exe' : 'krate');
  mkdirSync(dirname(own), { recursive: true });
  copyFileSync(krate, own);
  const upgrade = async (ok, extra) => {
    const p = run(own, ['upgrade', '9.9.9'], { ...env, FAKE_PM_REPLACES: pkg, ...extra });
    await p.done;
    check(p.code === ok, `an installed krate upgrades itself with ${ok} (${p.code})`, p.log);
  };
  await upgrade(1, { FAKE_PM_FAILS: '1' });
  const still = run(own, ['version']);
  await still.done;
  check(still.code === 0 && still.log.includes('krate v'), 'krate still runs after a failed upgrade', still.log);
  await upgrade(0);
  check(statSync(own).size === 3 && !existsSync(`${pkg}-old`), 'the package manager replaced the running krate');
  if (windows) {
    // What the upgrades moved away is deleted by the next krate, from any
    // place under node_modules.
    const moved = () => (existsSync(join(tmpdir(), 'krate-old')) ? readdirSync(join(tmpdir(), 'krate-old')) : []);
    check(moved().length > 0, 'the running file was moved away');
    rmSync(own);
    copyFileSync(krate, own);
    await run(own, ['version']).done;
    check(!moved().length, 'the next krate deletes it', moved().join('\n'));
  }
  rmSync(pkg, { recursive: true });
  put('package.json', files['package.json']);
  registry.close();
});

await section('krate deploy --target node', async () => {
  // The portable server is JavaScript: it cannot run the Rust host.
  const refused = await cli(['deploy', '--target', 'node'], 1);
  check(refused.includes('Rust API routes') && refused.includes('--target docker'), 'a deploy without its Rust API routes is refused', refused);
  rmSync(join(dir, 'src/api/rust'), { recursive: true });
  await cli(['deploy', '--target', 'node']);
  const server = Object.keys(tree(dir)).find((f) => !f.startsWith('node_modules') && f.endsWith('server/server.mjs'));
  if (!check(server, 'deploy writes server.mjs', Object.keys(tree(dir)).filter((f) => f.endsWith('.mjs')).join('\n'))) return;
  await serve('server.mjs', process.execPath, [join(dir, server)], { PORT: '0', HOST: '127.0.0.1', KRATE_ACTION_SECRET: 'smoke-secret-0123456789' }, async (base, p) => {
    await has(base, '/', ['static page', 'hello'], p);
    await has(base, '/posts/second/', 'second text', p);
    await has(base, '/now/', ['request page', 'note-7 stamped'], p);
    await has(base, '/stream/', 'late part', p);
    await has(base, '/api/items/42', ['"id":"42"', 'shared code'], p);
    await has(base, '/with%20space.txt', 'spaced file', p);
    await has(base, '/missing/page/', '', p, 404);
    await statusPages(base, p);
    if (browser) await errorPagesInBrowser((process.env.KRATE_BROWSER || '').split(',')[0].trim(), base);
  });
});

await section('krate clean', async () => {
  // Outside the project here: its path has a "%", which LLVM's linker cannot
  // write to.
  const cleaned = await cli(['clean']);
  check(!existsSync(dist), 'clean removes the output');
  check(/Removed .*krate[\\/]rust-api[\\/]/.test(cleaned), "clean removes cargo's output", cleaned);
  await cli(['build']);
});

await browser?.close();
if (process.env.KRATE_SMOKE_KEEP !== '1') {
  try {
    rmSync(top, { recursive: true, force: true, maxRetries: 8, retryDelay: 250 });
  } catch (e) {
    check(false, `nothing keeps the project's files open: ${e.message}`);
  }
} else console.log(`kept ${top}`);
if (failures.length) {
  console.error(`\n${failures.length} failed on ${process.platform} ${process.arch}:\n`);
  for (const f of failures) console.error(`  - ${f}\n`);
}
process.exit(failures.length ? 1 : 0);
