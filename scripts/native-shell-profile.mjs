#!/usr/bin/env node
/**
 * Records what the native shell does while it shows pages, for a build that is
 * optimized for that (profile-guided optimization).
 *
 *   node scripts/native-shell-profile.mjs <instrumented shell> <out.profdata> [directory of built apps]
 *
 * The shell has to be built with `-Cprofile-generate`, by the same compiler,
 * for the same target and with the same profile and features as the one that
 * will use the result: functions are found by their names and their shape.
 * It opens windows. The merge needs `rustup component add llvm-tools`.
 */
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { pages } from '../crates/krate-native-shell/tools/profile/pages.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const tools = join(root, 'crates', 'krate-native-shell', 'tools');
const PAGE = readFileSync(join(tools, 'bench', 'page.js'), 'utf8');
const rest = (ms) => new Promise((done) => setTimeout(done, ms));

/** `llvm-profdata` of the toolchain that compiles, whose format it has to be. */
export function profdataTool() {
  const out = (args) => spawnSync('rustc', args, { cwd: root, encoding: 'utf8' }).stdout ?? '';
  const host = out(['-vV']).match(/^host: (.*)$/m)?.[1] ?? '';
  const tool = join(out(['--print', 'sysroot']).trim(), 'lib', 'rustlib', host, 'bin', `llvm-profdata${process.platform === 'win32' ? '.exe' : ''}`);
  return existsSync(tool) ? tool : null;
}

class Shell {
  constructor(program, app, raw) {
    const env = { ...process.env, KRATE_NATIVE_RENDERER: 'native', LLVM_PROFILE_FILE: join(raw, '%p-%m.profraw') };
    this.child = spawn(resolve(program), ['--dev', app], { env, stdio: ['pipe', 'pipe', 'inherit'] });
    this.child.stdin.on('error', () => {});
    this.ended = new Promise((done, no) => {
      this.child.on('exit', (code, signal) => done(signal ?? code));
      this.child.on('error', no);
    });
    this.lines = createInterface({ input: this.child.stdout })[Symbol.asyncIterator]();
    // An instrumented shell on a busy machine is slow, but not this slow.
    this.guard = setTimeout(() => this.child.kill(), 240_000);
  }
  async line() {
    const { value, done } = await this.lines.next();
    if (done) throw new Error('the shell ended early');
    return value.trim();
  }
  async query(js) {
    this.child.stdin.write(`query @json ${JSON.stringify(js)}\n`);
    const answer = await this.line();
    if (!answer.startsWith('ok')) throw new Error(answer.slice(0, 300));
    return JSON.parse(answer.slice(3) || 'null');
  }
  async loaded() {
    while ((await this.line()) !== 'ready') { /* what it says before */ }
    while (!(await this.query("performance.getEntriesByType('navigation')[0]?.loadEventEnd > 0"))) await rest(50);
  }
  /** Counters are written when the program ends by itself. */
  async close() {
    this.child.stdin.end();
    const how = await this.ended;
    clearTimeout(this.guard);
    if (how !== 0) throw new Error(`the shell ended with ${how}`);
  }
}

const did = (ok, what) => { if (!ok) throw new Error(`${what} did not do what it should`); };
async function measure(s, op, times) {
  did((await s.query(`krateBench.measure('${op}', ${times})`)).every((r) => r.ok), op);
}
/** `count` animation frames, each `by` pixels further. */
async function frames(s, count, by) {
  await s.query(`(() => {
    let n = 0;
    const max = Math.max(1, document.documentElement.scrollHeight - innerHeight);
    krateBench.times = null;
    const step = () => {
      const way = n * ${by}, lap = Math.floor(way / max);
      if (${by}) scrollTo({ top: lap % 2 ? max - (way % max) : way % max, behavior: 'instant' });
      if (++n < ${count}) requestAnimationFrame(step); else krateBench.times = [n];
    };
    requestAnimationFrame(step);
    return 1;
  })()`);
  while (!(await s.query('krateBench.times'))) await rest(100);
}

/** What is done on the page of an app, by its name. */
const work = {
  blank: async () => {},
  work: async (s) => { for (const op of ['clicks', 'typing', 'nodes', 'rows', 'dialog']) await measure(s, op, 4); },
  list: (s) => frames(s, 200, 50),
  moving: (s) => frames(s, 200, 0),
  article: async (s) => {
    await frames(s, 300, 50);
    for (const op of ['theme', 'toggle']) await measure(s, op, 4);
  },
};
work.docs = work.article;

/** An app directory for each page, as `krate native build` lays one out. */
function writeApps(dir) {
  for (const [name, html] of Object.entries(pages)) {
    mkdirSync(join(dir, name, 'dist'), { recursive: true });
    writeFileSync(join(dir, name, 'dist', 'index.html'), html);
    const window = { title: `Profile ${name}`, width: 1280, height: 800 };
    writeFileSync(join(dir, name, 'app.json'), JSON.stringify({ appId: `dev.krate.profile.${name}`, renderer: 'native', window }));
  }
  return dir;
}

async function main(program, out, apps) {
  if (!program || !out) throw new Error('usage: native-shell-profile.mjs <instrumented shell> <out.profdata> [directory of built apps]');
  const merge = profdataTool();
  if (!merge) throw new Error('llvm-profdata is missing: rustup component add llvm-tools');
  const top = mkdtempSync(join(tmpdir(), 'krate-profile-'));
  try {
    const raw = join(top, 'raw');
    mkdirSync(raw);
    apps ??= writeApps(join(top, 'apps'));
    for (const app of readdirSync(apps).filter((name) => work[name])) {
      // Starting is work too, and what every program does.
      for (let n = 0; n < 2; n++) {
        const s = new Shell(program, join(apps, app), raw);
        await s.loaded();
        await s.query(PAGE);
        await rest(800);
        if (n === 0) await work[app](s);
        await s.close();
      }
      console.log(`  ${app}`);
    }
    const files = readdirSync(raw).filter((f) => f.endsWith('.profraw')).map((f) => join(raw, f));
    if (files.length === 0) throw new Error('the shell wrote no counters: is it built with -Cprofile-generate?');
    mkdirSync(dirname(resolve(out)), { recursive: true });
    // Drawing has a version for each generation of processors, and only that of
    // this machine ran. Without an entry the others are compiled as ever; with
    // one that says never they would be made small, and slow where they do run.
    const done = spawnSync(merge, ['merge', '--no-function=[Aa]vx2|[Aa]vx512|[Ss]se4_2|7zlib_rs', '-o', out, ...files], { stdio: 'inherit' });
    if (done.status !== 0) throw new Error('llvm-profdata could not merge the counters');
    console.log(`${out}: ${(statSync(out).size / 1048576).toFixed(1)} MiB`);
  } finally {
    rmSync(top, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [program, out, apps] = process.argv.slice(2);
  main(program, out, apps).catch((e) => {
    console.error(`native-shell-profile: ${e.message}`);
    process.exit(1);
  });
}
