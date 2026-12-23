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
 * KRATE_NATIVE_GUI=1 also opens real windows, after the build.
 * KRATE_HOST_ONLY=build,window,dev,release leaves out the others. KRATE_SMOKE_KEEP=1
 * keeps the app, and KRATE_HOST_APP=<path> uses one that was kept.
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
// In seconds. Only something broken takes that long: every wait is for a state
// or an event, also on a machine that is slow and busy.
const LIMIT = 600;
const env = { ...process.env, NO_COLOR: '1' };
if (process.argv[3]) env.KRATE_SHELL = resolve(process.argv[3]);
const failures = [];
const check = (ok, what, detail = '') => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures.push(`${what}${detail ? `\n${String(detail).slice(-3000)}` : ''}`);
  return ok;
};
const run = (program, args, cwd) => {
  const r = spawnSync(program, args, { cwd, env, encoding: 'utf8', timeout: 2 * LIMIT * 1000 });
  return { ok: r.status === 0, out: `${r.stdout ?? ''}${r.stderr ?? ''}${r.error ?? ''}` };
};
const go = spawnSync('go', ['version']).status === 0;
const given = process.env.KRATE_HOST_APP;
const top = given ? dirname(given) : mkdtempSync(join(realpathSync.native(tmpdir()), 'krate rust é #1 '));
const app = given ?? join(top, 'my app');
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
use krate::Value;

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

// What needs a window, and one operation of every other area.

/// "ok", or the code of the error: some of it is not there on every system.
fn told<T>(of: Result<T>) -> String {
    of.map_or_else(|e| format!("{}: {e}", e.code()), |_| "ok".into())
}

pub async fn windows() -> Result<Value> {
    let id = sdk::window::open(sdk::window::Open {
        title: "Second".into(),
        width: 400,
        height: 300,
        path: "/".into(),
        ..Default::default()
    })
    .await?;
    sdk::window::set_title(&id, "Renamed").await?;
    let title = sdk::window::state(&id).await?.title;
    let there = sdk::window::list().await?.contains(&id);
    let bar = sdk::chrome::state(&id).await?.title_bar == sdk::chrome::TitleBar::Native;
    sdk::page::set_zoom(&id, 1.5).await?;
    let zoom = sdk::page::zoom(&id).await?;
    let views = sdk::window::views(&id).await?.len();
    sdk::window::close(&id).await?;
    Ok(json!([title, there, bar, zoom, views]))
}

pub async fn ask() -> Result<bool> {
    sdk::dialog::confirm("Rusty asks", "Is it there?").await
}

pub async fn menus() -> Result<()> {
    let save = sdk::menu::Item::new("save", "&Save");
    sdk::menu::set_app(&[sdk::menu::Item::submenu("File", vec![save])]).await
}

pub async fn next_click() -> Result<String> {
    let click = sdk::menu::events().next().await;
    Ok(click.ok_or(Error::new("end", "no click"))??.id)
}

pub async fn trays() -> String {
    let tray = sdk::tray::Tray {
        tooltip: "Rusty".into(),
        menu: vec![sdk::menu::Item::new("show", "Show")],
        ..Default::default()
    };
    told(sdk::tray::set(tray).await)
}

pub async fn next_tray() -> Result<String> {
    let click = sdk::tray::events().next().await;
    Ok(click.ok_or(Error::new("end", "no click"))??.id)
}

pub async fn notices() -> String {
    told(sdk::notify::show("Rusty", "says hello").await)
}

pub async fn areas() -> Result<Value> {
    let dir = sdk::os::app_data_dir().await?;
    let file = dir.join("note.txt");
    sdk::fs::write_text(&file, "a note").await?;
    let text = sdk::fs::read_text(&file).await?;
    let listed = sdk::fs::read_dir(&dir).await?.iter().any(|e| e.name == "note.txt" && e.size == 6);
    sdk::fs::remove(&file, false).await?;
    let ends = sdk::port::channel().await?;
    sdk::port::post(&ends.a, "hello").await?;
    let heard = sdk::port::listen::<String>(&ends.b).next().await;
    let heard = heard.and_then(|m| m.ok()?.data);
    Ok(json!({
        "fs": text == "a note" && listed && !sdk::fs::exists(&file).await?,
        "port": heard.as_deref() == Some("hello"),
        "automation": told(sdk::automation::endpoint().await),
        "cookies": told(sdk::cookies::list("https://example.com/").await),
        "crash": told(sdk::crash::list().await),
        "downloads": told(sdk::downloads::list().await),
        "extension": told(sdk::extension::declared().await),
        "media": told(sdk::media::policy().await),
        "offscreen": told(offscreen().await),
        "remote": told(sdk::remote::capabilities().await),
        "screen": told(sdk::screen::list().await),
        "theme": told(sdk::theme::get().await),
        "updater": told(sdk::updater::status().await),
        "worker": told(sdk::worker::list().await),
    }))
}

async fn offscreen() -> Result<()> {
    let id = sdk::offscreen::open(sdk::offscreen::Open {
        path: "/".into(),
        width: 200,
        height: 100,
    })
    .await?;
    let frame = sdk::offscreen::capture(&id, Default::default()).await?;
    sdk::window::close(&id).await?;
    if frame.data.starts_with(b"\\x89PNG") && frame.width >= 200 {
        return Ok(());
    }
    Err(Error::new("bad_picture", format!("{} x {}", frame.width, frame.height)))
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
import { greeting, crash, dies, double, flip, later, endless, kept, windows, ask, menus, next_click, trays, next_tray, notices, areas, LEFT } from '../lib/rusty.rs';
${go ? "import { Double } from '../lib/gopher.go';\n" : ''}
export default function Home() {
  const [text, setText] = createSignal('');
  const all = [greet, version, crash, dies, double, flip, later, endless, kept, windows, ask, menus, next_click, trays, next_tray, notices, areas${go ? ', Double' : ''}];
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

/** Calls a host function of an app. */
async function callAt(origin, cookie, fn, args = [], blobs = []) {
  const answer = await fetch(`${origin}/__krate/call`, {
    method: 'POST',
    headers: { cookie, origin, 'content-type': 'application/x-krate-frames' },
    body: frame({ calls: [{ id: 1, fn: `src/lib/${fn}`, args }] }, blobs),
    signal: AbortSignal.timeout(LIMIT * 1000),
  });
  return (await first(answer)) ?? {};
}

/** Uses the host code of an app that runs in browser mode. */
async function uses(origin, cookie, what) {
  const headers = { cookie, origin };
  const call = (...given) => callAt(origin, cookie, ...given);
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
  is(await Promise.race([next(), sleep(LIMIT * 1000, 'nothing', { ref: false })]), before + 1, 'a signal, and a stream that ends with its reader');
  watching.abort();
}

/** Starts a program that prints an address, and gives it to `use`. */
async function running(program, args, address, use) {
  const started = spawn(program, args, { cwd: top, env });
  let out = '';
  started.on('error', (e) => (out += e));
  for (const s of [started.stdout, started.stderr]) s.setEncoding('utf8').on('data', (d) => (out += d));
  const exited = new Promise((done) => started.on('exit', done));
  const until = async (done) => {
    for (const end = Date.now() + LIMIT * 1000; Date.now() < end; await sleep(50)) {
      if (await done()) return true;
      if (started.exitCode !== null) return false;
    }
    return false;
  };
  const text = { all: () => out };
  try {
    if (!check(await until(() => address.test(out)), `${args.join(' ').replace(app, 'app')} starts`, out)) return;
    const url = address.exec(out)[1];
    const first = await fetch(url, { redirect: 'manual' });
    const cookie = first.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ');
    await use(new URL(url).origin, cookie, until, text);
  } finally {
    if (windows) spawnSync('taskkill', ['/pid', String(started.pid), '/t', '/f']);
    else started.kill('SIGINT');
    // Nothing is checked of the end: a program that hangs only must not stay.
    if ((await Promise.race([exited, sleep(60_000, 'running', { ref: false })])) === 'running') started.kill('SIGKILL');
  }
}

async function develop() {
  await running(krate, ['native', 'dev', app, '--browser'], /Local\s+(http:\S+)\s/, async (origin, cookie, until, out) => {
    await uses(origin, cookie, 'dev');
    const rusty = 'src/lib/rusty.rs';
    // What the running program answers. While one replaces another there is none,
    // and the line of a restart may be that of an earlier edit, so the answer is
    // what tells that an edit has arrived.
    const says = (text) => async () => (await callAt(origin, cookie, 'rusty.greeting', ['x'])).ok === `${text} x state`;
    edit(rusty, '"one {name}', '"new {name}');
    check(await until(says('new')), 'dev: an edit arrives in the Rust host', out.all());
    check(await until(() => /Rust host.*restarted/.test(out.all())), 'dev: the feed says that it restarted', out.all());
    edit(rusty, 'Ok(format!("new', 'Ok(nothing!("new');
    check(await until(() => /rusty\.rs:12/.test(out.all())), 'dev: an error has its file and line', out.all());
    check(await until(says('new')), 'dev: the last good program still answers', out.all());
    edit(rusty, 'Ok(nothing!("new', 'Ok(format!("fixed');
    check(await until(says('fixed')), 'dev: the repair is there', out.all());
    const answers = new Set();
    const died = async () => {
      answers.add((await callAt(origin, cookie, 'rusty.dies')).err?.code);
      return out.all().includes('the Rust host has ended');
    };
    check(await until(died), 'dev: the log says that a program died', out.all());
    check([...answers].join(',') === 'unavailable', 'dev: a call of a program that dies', [...answers].join(','));
    edit(rusty, '"fixed', '"one');
    check(await until(says('one')), 'dev: the next edit starts it again', out.all());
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

/** Uses what needs a window, in one. The test drives the shell as `dev` does. */
async function windowed() {
  const shell = env.KRATE_SHELL ?? join(dirname(krate), `krate-shell${windows ? '.exe' : ''}`);
  const child = spawn(shell, ['--dev', file('dist-native/app')], { cwd: top, env });
  let errors = '';
  let rest = '';
  const waiting = [];
  child.stderr.setEncoding('utf8').on('data', (d) => (errors += d));
  child.stdout.setEncoding('utf8').on('data', (d) => {
    const lines = (rest + d).split('\n');
    rest = lines.pop();
    for (const line of lines) waiting.shift()?.(line);
  });
  child.on('exit', () => waiting.splice(0).forEach((done) => done('gone')));
  const line = () => Promise.race([new Promise((done) => waiting.push(done)), sleep(LIMIT * 1000, 'no answer', { ref: false })]);
  const send = (text) => {
    const answer = line();
    child.stdin.write(`${text}\n`);
    return answer;
  };
  const query = (js) => send(`query-in main @json ${JSON.stringify(js)}`);
  const until = async (done) => {
    for (const end = Date.now() + LIMIT * 1000; Date.now() < end && child.exitCode === null; await sleep(50)) {
      if (await done()) return true;
    }
    return false;
  };
  const is = (got, want, name) => check(got === want, `window: ${name}`, `${got}\n${errors}`);
  try {
    if (!is(await line(), 'ready', 'it opens')) return;
    await query(`(${(() => {
      globalThis.host = async (name, ...args) => {
        const json = new TextEncoder().encode(JSON.stringify({ calls: [{ id: 1, fn: `src/lib/rusty.${name}`, args }] }));
        const body = new Uint8Array(json.length + 6);
        new DataView(body.buffer).setUint32(0, json.length);
        body.set(json, 4);
        const back = await (await fetch('/__krate/call', { method: 'POST', body })).arrayBuffer();
        const r = JSON.parse(new TextDecoder().decode(new Uint8Array(back, 4, new DataView(back).getUint32(0))));
        return r.err ? `${r.err.code}: ${r.err.message}` : r.ok;
      };
      globalThis.later = (name) => {
        globalThis.got = undefined;
        globalThis.host(name).then((v) => (globalThis.got = v));
      };
    }).toString()})()`);
    is(await query("host('windows')"), 'ok ["Renamed",true,true,1.5,1]', 'window, chrome and page');
    is(await query("host('menus')"), 'ok null', 'menu');
    // A click may come before somebody listens, so it comes until one is heard.
    await query("later('next_click')");
    const heard = (area, event) => until(async () => {
      await send(`emit ${area} ${event}`);
      return (await query('globalThis.got !== undefined')) === 'ok true';
    });
    check(await heard('menu', '{"id":"save","window":"main","checked":false}'), 'window: a click on the menu comes');
    is(await query('got'), 'ok "save"', 'the item of the click');
    const tray = await query("host('trays')");
    // Not every desktop has a tray or shows notifications. The answer is what
    // the program got of the shell, which the line tells.
    check(/^ok "(ok|\w+: .+)"$/s.test(tray), `window: tray (${tray})`, tray);
    await query("later('next_tray')");
    check(await heard('tray', '{"kind":"menu","id":"show"}'), 'window: a click on the tray comes');
    is(await query('got'), 'ok "show"', 'the item of the tray');
    const notice = await query("host('notices')");
    check(/^ok "(ok|\w+: .+)"$/s.test(notice), `window: notify (${notice})`, notice);
    const areas = JSON.parse((await query("host('areas')")).replace(/^ok /, ''));
    check(areas.fs === true && areas.port === true, 'window: fs and port', JSON.stringify(areas));
    for (const area of ['automation', 'cookies', 'crash', 'downloads', 'extension', 'media', 'offscreen', 'remote', 'screen', 'theme', 'worker']) {
      // Linux has them all. Elsewhere an engine may not have one, and says so.
      const known = areas[area] === 'ok' || (process.platform !== 'linux' && areas[area].startsWith('unsupported: '));
      check(known, `window: ${area}${areas[area] === 'ok' ? '' : ` (${areas[area]})`}`, areas[area]);
    }
    check(/updat/.test(areas.updater), 'window: updater, which the app has not', areas.updater);
    if (process.platform === 'linux' && spawnSync('xdotool', ['version']).status === 0) {
      await query("later('ask')");
      const answered = await until(async () => {
        spawnSync('xdotool', ['search', '--name', 'Rusty asks', 'windowfocus', '--sync', 'key', '--clearmodifiers', 'Return'], { timeout: 5000 });
        return (await query('globalThis.got !== undefined')) === 'ok true';
      });
      check(answered, 'window: the dialog is answered', errors);
      is(await query('got'), 'ok true', 'dialog');
    }
    is(await send('quit'), 'ok', 'it quits');
  } finally {
    child.kill('SIGKILL');
  }
}

async function release() {
  // A release would have to bring Node.
  edit('krate.config.ts', ON_NODE, '');
  write('src/lib/noded.host.ts', 'export async function version() { return "none"; }\n');
  const built = run(krate, ['native', 'build', app, '--release'], top);
  if (!check(built.ok, 'build --release', built.out)) return;
  const report = JSON.parse(read('dist-native/report.json'));
  check(report.rustHost && ['kv', 'os', 'dialog', 'chrome'].every((a) => report.rustImports?.includes(a)), 'report.json', JSON.stringify(report));
  const [target] = report.targets;
  check(target && !target.host, 'one file', JSON.stringify(report.targets));
  await running(file(`dist-native/${target.binary}`), ['--browser'], /url (http:\S+)\s/, (origin, cookie) => uses(origin, cookie, 'release'));
}

try {
  if (given || create()) {
    const only = process.env.KRATE_HOST_ONLY?.split(',');
    const wants = (part) => !only || only.includes(part);
    // First: a watcher of macOS may tell late of files written just before it
    // started, and would restart the hosts while they are used.
    if (wants('build')) build();
    if (wants('window') && process.env.KRATE_NATIVE_GUI === '1') await windowed();
    if (wants('dev')) await develop();
    if (wants('release')) await release();
  }
} finally {
  if (given || process.env.KRATE_SMOKE_KEEP === '1') console.log(`kept ${app}`);
  else rmSync(top, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
if (failures.length) {
  console.error(`\n${failures.length} failed:\n${failures.join('\n\n')}`);
  process.exit(1);
}
console.log('all checks of Rust host code passed');
