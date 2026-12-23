#!/usr/bin/env node
/**
 * One desktop app with host code in Rust, in Go, and in TypeScript in the shell
 * and on Node, and with an API route in Rust for the web, developed, built and
 * released with the shell. The release has no Node.
 *
 *   node scripts/rust-native-host.mjs target/debug/krate-rs [target/debug/krate-shell]
 *
 * Needs cargo, and built packages/core, runtime and app. Without the go
 * command the app has no Go. The path of the app has a space, a non-ASCII letter
 * and "#". Every check runs, and all failures are listed at the end.
 * KRATE_HOST_ONLY=dev,build,release leaves out the others. KRATE_SMOKE_KEEP=1
 * keeps the app.
 */
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..');
const krate = resolve(process.argv[2] || '');
if (!process.argv[2] || !existsSync(krate)) {
  console.error('usage: rust-native-host.mjs <krate binary> [krate-shell binary]');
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
  const r = spawnSync(program, args, { cwd, env, encoding: 'utf8', timeout: 900_000 });
  return { ok: r.status === 0, out: `${r.stdout ?? ''}${r.stderr ?? ''}${r.error ?? ''}` };
};
const go = spawnSync('go', ['version']).status === 0;
const top = mkdtempSync(join(realpathSync.native(tmpdir()), 'krate rust é #1 '));
const app = join(top, 'my app');
const file = (path) => join(app, ...path.split('/'));
const read = (path) => readFileSync(file(path), 'utf8');
const write = (path, text) => {
  mkdirSync(dirname(file(path)), { recursive: true });
  writeFileSync(file(path), text);
};
const edit = (path, from, to) => {
  const text = read(path);
  if (!text.includes(from)) throw new Error(`${path} has no ${from}`);
  writeFileSync(file(path), text.replace(from, to));
};

const RUST = `use std::time::{Duration, SystemTime};

use krate::prelude::*;

pub static LEFT: Signal<u32> = Signal::new(0);

pub fn greeting(name: String) -> Result<String> {
    if name.is_empty() {
        return Err(Error::new("no_name", "who is it?").with_data(json!({ "at": 1 })));
    }
    Ok(format!("one {name} {}", crate::_state::prefix()))
}

pub async fn crash() -> u32 {
    panic!("on purpose")
}

pub fn dies() {
    std::process::abort()
}

pub fn double(n: i64) -> i64 {
    2 * n
}

pub fn flip(mut data: Vec<u8>) -> Vec<u8> {
    data.reverse();
    data
}

pub fn later(at: SystemTime) -> SystemTime {
    at + Duration::from_secs(1)
}

struct Leaves;

impl Drop for Leaves {
    fn drop(&mut self) {
        LEFT.update(|n| *n += 1);
    }
}

pub fn endless() -> impl Stream<Item = u32> {
    stream(|to| async move {
        let _leaves = Leaves;
        for n in 0.. {
            to.send(n).await;
        }
    })
}

pub async fn kept(value: String) -> Result<(String, bool)> {
    sdk::kv::set("kept", &value).await?;
    let back: Option<String> = sdk::kv::get("kept").await?;
    let dir = sdk::os::app_data_dir().await?;
    Ok((back.unwrap_or_default(), dir.is_dir()))
}
`;
const STATE = `pub struct State(&'static str);

pub async fn init() -> krate::Result<State> {
    println!("init runs");
    Ok(State("state"))
}

pub fn prefix() -> &'static str {
    krate::state::<State>().0
}
`;
const ON_NODE = "host: { islands: { 'src/lib/noded.host.ts': 'node' } },";
const PAGE = `import { createSignal } from '@krate/runtime';
import { greet } from '../lib/greet.host';
import { version } from '../lib/noded.host';
import { greeting, crash, dies, double, flip, later, endless, kept, LEFT } from '../lib/rusty.rs';
${go ? "import { Double } from '../lib/gopher.go';\n" : ''}
export default function Home() {
  const [text, setText] = createSignal('');
  const all = [greet, version, crash, dies, double, flip, later, endless, kept${go ? ', Double' : ''}];
  return (
    <main>
      <h1>Rusty</h1>
      <button onClick={async () => setText(await greeting('a') + all.length)}>Go</button>
      <p>{text()} {LEFT()}</p>
    </main>
  );
}
`;

function create() {
  const made = run(krate, ['native', 'init', app, '--rust'], top);
  if (!check(made.ok, 'init --rust', made.out)) return false;
  mkdirSync(file('node_modules/@krate'), { recursive: true });
  for (const name of ['app', 'core', 'runtime']) {
    symlinkSync(join(repo, 'packages', name), file(`node_modules/@krate/${name}`), windows ? 'junction' : 'dir');
  }
  write('src/lib/rusty.rs', RUST);
  write('src/_state.rs', STATE);
  write('src/pages/index.tsx', PAGE);
  // The site that the project also is; the app has nothing of it.
  write('src/api/hello.rs', 'pub async fn GET() -> &\'static str { "from the route" }\n');
  write('src/lib/noded.host.ts', 'export async function version() { return process.versions.node; }\n');
  edit('krate.config.ts', 'native: {', `native: {\n    ${ON_NODE}`);
  if (go) {
    const native = join(repo, 'packages', 'native').replaceAll('\\', '/');
    const module = 'github.com/kratejs/krate/packages/native';
    write('src/lib/gopher.go', `package lib\n\nimport "${module}/krate"\n\nfunc Double(_ krate.Ctx, n int) int { return 2 * n }\n`);
    write('go.mod', `module my-app\n\ngo 1.26.1\n\nrequire ${module} v0.0.0\n\nreplace ${module} => ${JSON.stringify(native)}\n`);
    const tidy = run('go', ['mod', 'tidy'], app);
    check(tidy.ok, 'go mod tidy', tidy.out);
  }
  return true;
}

/** A frame of the protocol with a JSON text and binary values. */
function frame(value, blobs = []) {
  const json = Buffer.from(JSON.stringify(value));
  const parts = [Buffer.alloc(4), json, Buffer.alloc(2)];
  parts[0].writeUInt32BE(json.length);
  parts[2].writeUInt16BE(blobs.length);
  for (const b of blobs) {
    const size = Buffer.alloc(4);
    size.writeUInt32BE(b.length);
    parts.push(size, Buffer.from(b));
  }
  return Buffer.concat(parts);
}

// The frames of an answer, one after the other.
async function* frames(answer) {
  let data = Buffer.alloc(0);
  for await (const chunk of answer.body) {
    data = Buffer.concat([data, chunk]);
    for (;;) {
      if (data.length < 4) break;
      let at = 4 + data.readUInt32BE(0);
      if (data.length < at + 2) break;
      const json = JSON.parse(data.subarray(4, at).toString());
      const count = data.readUInt16BE(at);
      at += 2;
      const blobs = [];
      while (blobs.length < count && data.length >= at + 4 && data.length >= at + 4 + data.readUInt32BE(at)) {
        blobs.push([...data.subarray(at + 4, at + 4 + data.readUInt32BE(at))]);
        at += 4 + data.readUInt32BE(at);
      }
      if (blobs.length < count) break;
      data = data.subarray(at);
      yield { ...json, blobs };
    }
  }
}

/** The first frame, which is all there is of one call. */
async function first(answer) {
  const all = frames(answer);
  const { value } = await all.next();
  await all.return();
  return value;
}

/** Uses the host code of an app that runs in browser mode. */
async function uses(origin, cookie, what) {
  const headers = { cookie, origin, 'content-type': 'application/x-krate-frames' };
  const call = async (fn, args = [], blobs = []) => {
    const body = frame({ calls: [{ id: 1, fn: `src/lib/${fn}`, args }] }, blobs);
    const answer = await fetch(`${origin}/__krate/call`, { method: 'POST', headers, body });
    return (await first(answer)) ?? {};
  };
  const is = (got, want, name) => check(JSON.stringify(got) === JSON.stringify(want), `${what}: ${name}`, JSON.stringify(got));
  const hello = await call('rusty.greeting', ['two']);
  check(/^\w+ two state$/.test(hello.ok), `${what}: a call, with shared state`, JSON.stringify(hello));
  const error = (await call('rusty.greeting', [''])).err;
  is([error?.code, error?.message, error?.data], ['no_name', 'who is it?', { at: 1 }], 'an error with its data');
  const panic = await call('rusty.crash');
  check(panic.err?.code === 'panic', `${what}: a panic is an error`, JSON.stringify(panic));
  const flipped = await call('rusty.flip', [{ $b: 0 }], [[1, 2, 3]]);
  is([flipped.ok, flipped.blobs], [{ $b: 0 }, [[3, 2, 1]]], 'bytes');
  is((await call('rusty.later', [{ $d: '2026-01-01T00:00:00.000Z' }])).ok, { $d: '2026-01-01T00:00:01.000Z' }, 'a date');
  is((await call('rusty.kept', [what])).ok, [what, true], 'the native API');
  is((await call('rusty.double', [21])).ok, 42, 'a number');
  if (go) is((await call('gopher.Double', [21])).ok, 42, 'Go beside it');
  is(typeof (await call('greet.host.greet', ['a'])).ok, 'string', 'TypeScript beside it');
  if (what !== 'release') is((await call('noded.host.version')).ok, process.versions.node, 'Node beside it');

  const watching = new AbortController();
  const names = 'src/lib/rusty.LEFT';
  const signals = frames(await fetch(`${origin}/__krate/signals?names=${names}`, { headers, signal: watching.signal }));
  const next = async () => (await signals.next()).value?.v;
  const before = await next();
  const { stream } = await call('rusty.endless');
  const reading = new AbortController();
  const values = frames(await fetch(`${origin}/__krate/stream/${stream}`, { headers, signal: reading.signal }));
  is([(await values.next()).value?.v, (await values.next()).value?.v], [0, 1], 'a stream');
  reading.abort();
  // The code of the stream is dropped when its reader leaves, and says so.
  is(await Promise.race([next(), sleep(20_000, 'nothing')]), before + 1, 'a signal, and a stream that ends with its reader');
  watching.abort();
}

/** Starts a program that prints an address, and gives it to `use`. */
async function running(program, args, address, use) {
  const started = spawn(program, args, { cwd: top, env });
  let out = '';
  started.on('error', (e) => (out += e));
  for (const s of [started.stdout, started.stderr]) s.setEncoding('utf8').on('data', (d) => (out += d));
  const exited = new Promise((done) => started.on('exit', done));
  const until = async (done, seconds) => {
    for (let n = 0; n < seconds * 20; n++) {
      if (await done()) return true;
      if (started.exitCode !== null) return false;
      await sleep(50);
    }
    return false;
  };
  const text = { all: () => out, clear: () => (out = '') };
  try {
    if (!check(await until(() => address.test(out), 900), `${args.join(' ').replace(app, 'app')} starts`, out)) return;
    const url = address.exec(out)[1];
    const first = await fetch(url, { redirect: 'manual' });
    const cookie = first.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ');
    await use(new URL(url).origin, cookie, until, text);
  } finally {
    if (windows) spawnSync('taskkill', ['/pid', String(started.pid), '/t', '/f']);
    else started.kill('SIGINT');
    if ((await Promise.race([exited, sleep(15_000, 'running')])) === 'running') started.kill('SIGKILL');
  }
}

async function develop() {
  await running(krate, ['native', 'dev', app, '--browser'], /Local\s+(http:\S+)/, async (origin, cookie, until, out) => {
    await uses(origin, cookie, 'dev');
    const rusty = 'src/lib/rusty.rs';
    const greeting = async () => {
      const headers = { cookie, origin, 'content-type': 'application/x-krate-frames' };
      const body = frame({ calls: [{ id: 1, fn: 'src/lib/rusty.greeting', args: ['x'] }] });
      const answer = await fetch(`${origin}/__krate/call`, { method: 'POST', headers, body });
      return (await first(answer))?.ok;
    };
    out.clear();
    edit(rusty, '"one {name}', '"new {name}');
    check(await until(() => /Rust host.*restarted/.test(out.all()), 120), 'dev: an edit restarts the Rust host', out.all());
    check((await greeting()) === 'new x state', 'dev: the edit is there', await greeting());
    out.clear();
    edit(rusty, 'Ok(format!("new', 'Ok(nothing!("new');
    check(await until(() => /rusty\.rs:11/.test(out.all()), 120), 'dev: an error has its file and line', out.all());
    check((await greeting()) === 'new x state', 'dev: the last good program still answers');
    out.clear();
    edit(rusty, 'Ok(nothing!("new', 'Ok(format!("fixed');
    check(await until(() => /Rust host.*restarted/.test(out.all()), 120), 'dev: the repair', out.all());
    check((await greeting()) === 'fixed x state', 'dev: the repair is there', await greeting());
    edit(rusty, '"fixed', '"one');
    check(await until(async () => (await greeting()) === 'one x state', 120), 'dev: another edit');
    const dies = await fetch(`${origin}/__krate/call`, {
      method: 'POST',
      headers: { cookie, origin, 'content-type': 'application/x-krate-frames' },
      body: frame({ calls: [{ id: 1, fn: 'src/lib/rusty.dies', args: [] }] }),
    });
    const dead = await first(dies);
    check(dead?.err?.code === 'unavailable', 'dev: a call of a program that dies', JSON.stringify(dead));
    check(await until(() => out.all().includes('the Rust host has ended'), 20), 'dev: the log says that it ended', out.all());
  });
}

function build() {
  const built = run(krate, ['native', 'build', app], top);
  if (!check(built.ok, 'build', built.out)) return;
  const manifest = JSON.parse(read('dist-native/app/app.json'));
  check(existsSync(file(`dist-native/app/${manifest.rusthost?.binary}`)), 'the Rust host in the app', JSON.stringify(manifest));
  check(/rust host/.test(built.out), 'the Rust host in the summary', built.out);
  const types = read('.krate/native/types/src/lib/rusty.rs.d.ts');
  check(types.includes('flip(data: Uint8Array, opts?: CallOptions): Promise<Uint8Array>'), 'types for the editor', types);
}

async function release() {
  // A release would have to bring Node.
  edit('krate.config.ts', ON_NODE, '');
  write('src/lib/noded.host.ts', 'export async function version() { return "none"; }\n');
  const built = run(krate, ['native', 'build', app, '--release'], top);
  if (!check(built.ok, 'build --release', built.out)) return;
  const report = JSON.parse(read('dist-native/report.json'));
  check(report.rustHost && report.rustImports?.join(',') === 'kv,os', 'report.json', JSON.stringify(report));
  const [target] = report.targets;
  check(target && !target.host, 'one file', JSON.stringify(report.targets));
  await running(file(`dist-native/${target.binary}`), ['--browser'], /url (http:\S+)/, (origin, cookie) => uses(origin, cookie, 'release'));
}

try {
  if (create()) {
    const only = process.env.KRATE_HOST_ONLY?.split(',');
    const wants = (part) => !only || only.includes(part);
    if (wants('dev')) await develop();
    if (wants('build')) build();
    if (wants('release')) await release();
  }
} finally {
  if (process.env.KRATE_SMOKE_KEEP === '1') console.log(`kept ${app}`);
  else rmSync(top, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
if (failures.length) {
  console.error(`\n${failures.length} failed:\n${failures.join('\n\n')}`);
  process.exit(1);
}
console.log('all checks of Rust host code passed');
