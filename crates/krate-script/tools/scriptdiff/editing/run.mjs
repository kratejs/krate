// Editing, selection, clipboard and dragging: the same page and the same input in
// Chromium and in the native document. After each step the events, the text, the
// value and the selection are compared.
//
//   node run.mjs --bin <krate-headless> --out <dir> [--only text] [--fonts map.txt]
//       [--playwright <index.mjs>] [--record]   (--record writes Chromium's side down,
//       and later runs compare with that unless --live is given)
//
// --check fails when any selected scenario differs or none ran.
// With --mac-shortcuts, compare the recorded Chromium steps with the equivalent
// editing shortcuts on macOS. Only native key chords and modified clicks change.
// The default compares literal keys. Drag modifiers and held keys stay literal.
//
// Compiled pages: `--emit <dir>` writes their scripts down. Build the runner with them,
//   KRATE_EDITING_SCRIPTS=<dir> cargo build -p krate-native-renderer --example editing
// and run it with `--compiled --bin <target>/debug/examples/editing`.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { spawn } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const a = {};
for (let i = 2; i < process.argv.length; i++) {
  const m = /^--(.+)$/.exec(process.argv[i]);
  if (m) a[m[1]] = process.argv[i + 1] === undefined || process.argv[i + 1].startsWith('--') ? true : process.argv[++i];
}
if (!a.emit && (!a.out || !(a.bin || a.record))) {
  console.error('usage: run.mjs --bin <krate-headless> --out <dir> [--only text] [--fonts map.txt] [--record] [--live]');
  process.exit(2);
}
if (a.out) fs.mkdirSync(a.out, { recursive: true });
const RECORDER = path.join(here, 'recorder.js');
const VIEW = { width: 800, height: 600 };
const STYLE = 'body{margin:20px;font:16px/24px "Liberation Sans",sans-serif}p{margin:0 0 12px}input,textarea,select{font:16px "Liberation Sans",sans-serif}[contenteditable]{outline:0}';

const all = [];
for (const file of fs.readdirSync(path.join(here, 'scenarios')).sort()) {
  const { default: list } = await import(pathToFileURL(path.join(here, 'scenarios', file)).href);
  for (const s of list) all.push({ area: file.replace(/^\d+-|\.mjs$/g, ''), ...s });
}
const wanted = all.filter((s) => !a.only || a.only.split(',').some((w) => `${s.area} ${s.name}`.includes(w)));
const names = new Set();
for (const s of all) {
  const n = `${s.area} ${s.name}`;
  if (names.has(n)) throw new Error(`two scenarios are called ${n}`);
  names.add(n);
}

const page = (s) => `<!doctype html><html><head><meta charset="utf-8"><title>t</title><style>${STYLE}${s.css || ''}</style></head><body>${s.html}${s.script || s.record !== undefined || true ? `<script>for (const e of document.querySelectorAll('[id]')) window[e.id] = e;__record(${(s.record || ['edit', 'clip']).map((k) => `'${k}'`)});${s.script || ''}</script>` : ''}</body></html>`;

const MODS = { Shift: 1, Control: 2, Alt: 4, Meta: 8 };

class Chromium {
  static async start() {
    const from = a.playwright || 'playwright';
    const { chromium } = await import(from.startsWith('/') ? pathToFileURL(from).href : from);
    const args = ['--font-render-hinting=none', '--disable-lcd-text', '--allow-file-access-from-files'];
    return chromium.launch({ args });
  }
  static async open(browser, url) {
    const context = await browser.newContext({ viewport: VIEW, timezoneId: 'UTC', locale: 'en-US' });
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    const c = new Chromium();
    c.context = context;
    c.page = await context.newPage();
    c.errors = [];
    c.page.on('pageerror', (e) => c.errors.push(e.message));
    await c.page.addInitScript({ path: RECORDER });
    await c.page.goto(url);
    return c;
  }
  eval(source) {
    return this.page.evaluate(source);
  }
  async mouse(kind, x, y, button, mods, count) {
    const m = this.page.mouse;
    const keys = Object.keys(MODS).filter((k) => mods & MODS[k]);
    for (const k of keys) await this.page.keyboard.down(k);
    const o = { button: ['left', 'middle', 'right'][button], clickCount: count };
    if (kind === 'move') await m.move(x, y);
    else await m[kind](o);
    for (const k of keys) await this.page.keyboard.up(k);
  }
  async key(spec) {
    await this.page.keyboard.press(spec);
  }
  async hold(kind, key) {
    await this.page.keyboard[kind](key);
  }
  async rest() {
    // A frame and the tasks after it.
    await this.page.evaluate(() => new Promise((r) => requestAnimationFrame(() => setTimeout(r, 30))));
  }
  async close() {
    await this.context.close();
  }
}

class Native {
  constructor(root, file) {
    const args = ['--root', root, '--page', file, '--viewport', `${VIEW.width}x${VIEW.height}`, '--init', RECORDER];
    // Use the same date field order as the en-US Chromium recording.
    if (a.compiled && process.platform === 'darwin') args.push('-AppleLocale', 'en_US');
    const env = { ...process.env, TZ: 'UTC' };
    if (a.fonts && a.compiled) env.KRATE_RENDER_FONTS = a.fonts;
    else if (a.fonts) args.push('--fonts', a.fonts);
    this.proc = spawn(a.bin, args, { stdio: ['pipe', 'pipe', 'pipe'], env });
    this.err = '';
    this.gone = false;
    this.proc.stderr.on('data', (d) => (this.err += d));
    this.waiting = [];
    readline.createInterface({ input: this.proc.stdout }).on('line', (l) => this.waiting.shift()?.resolve(l));
    this.proc.on('exit', (c, sig) => {
      this.gone = true;
      for (const w of this.waiting.splice(0)) w.reject(new Error(`native exited (${sig || c}): ${this.err.slice(-600)}`));
    });
    this.proc.stdin.on('error', () => {});
  }
  async ok(line) {
    if (this.gone) throw new Error(`native exited: ${this.err.slice(-600)}`);
    const reply = await new Promise((resolve, reject) => {
      this.waiting.push({ resolve, reject });
      this.proc.stdin.write(line.replace(/\n/g, ' ') + '\n');
    });
    if (!reply.startsWith('ok')) throw new Error(`native: ${line.slice(0, 80)}: ${reply.slice(0, 300)}`);
    return reply.slice(3);
  }
  async eval(source) {
    if (this.texts) {
      const n = this.texts.indexOf(source);
      if (n < 0) throw new Error(`not compiled: ${source.slice(0, 80)}`);
      return JSON.parse((await this.ok(`eval krate:${n}`)) || 'null');
    }
    return JSON.parse((await this.ok(`eval (0,eval)(${JSON.stringify(source)})`)) || 'null');
  }
  mouse(kind, x, y, button, mods, count, click = false) {
    if (click && a['mac-shortcuts'] && (mods & MODS.Control)) mods = (mods & ~MODS.Control) | MODS.Meta;
    return this.ok(`mouse ${kind} ${x} ${y} ${button} ${mods}`);
  }
  async key(spec) {
    if (a['mac-shortcuts'] && spec.startsWith('Control+')) {
      spec = spec.replace(/Home$/, 'ArrowUp').replace(/End$/, 'ArrowDown');
      const byWord = /ArrowLeft|ArrowRight|Backspace|Delete/.test(spec);
      spec = spec === 'Control+y' ? 'Meta+Shift+z' : spec.replace('Control+', byWord ? 'Alt+' : 'Meta+');
    }
    // A key with modifiers is several, as hands press them.
    const mods = Object.keys(MODS).filter((m) => spec.startsWith(m + '+') || spec.includes('+' + m + '+'));
    const text = this.spec(spec);
    let held = '';
    for (const m of mods) {
      await this.ok(`keydown ${held}${m}`);
      held += `${{ Shift: 'shift', Control: 'ctrl', Alt: 'alt', Meta: 'meta' }[m]}+`;
    }
    await this.ok(`keydown ${text}`);
    await this.ok(`keyup ${text}`);
    for (const m of mods.reverse()) await this.ok(`keyup ${m}`);
  }
  spec(spec) {
    return (`${spec.replace(/Control\+/g, 'ctrl+').replace(/Shift\+/g, 'shift+').replace(/Alt\+/g, 'alt+').replace(/Meta\+/g, 'meta+').replace(/\+ $/, '+Space').replace(/^ $/, 'Space')}`);
  }
  hold(kind, key) {
    return this.ok(`key${kind} ${key}`);
  }
  rest() {
    return this.ok('idle');
  }
  close() {
    this.proc.stdin.end('quit\n');
    setTimeout(() => this.gone || this.proc.kill(), 1500).unref();
  }
}

// Playwright reports a returned DOM node as a reference. Preserve the
// distinction between an actual Node and an ordinary empty object.
const evaled = (text) => `Promise.resolve((() => { ${/^return |;/.test(text) ? text : `return (${text})`} })()).then((v) => v === undefined ? null : v instanceof Node ? "ref: <Node>" : v)`;
const stateOf = (s) => `__state(${JSON.stringify({ html: s.show, values: s.values, quiet: s.quiet, also: s.also })})`;

// The texts that a scenario evaluates, in the order it first does: a compiled
// page has to have them built in.
async function textsOf(s) {
  const texts = [];
  const fake = {
    dry: true,
    set clicked(_) {},
    async eval(source) {
      if (!texts.includes(source)) texts.push(source);
      return source.startsWith('__point') ? [0, 0] : null;
    },
    async mouse() {},
    async key() {},
    async hold() {},
    async rest() {},
  };
  await play(fake, s);
  return texts;
}

// The scripts of a scenario's page and its texts, as one module.
async function moduleOf(s) {
  const texts = (await textsOf(s)).map((t) => (s.also && t === stateOf(s) ? `${t.slice(0, -2)}, also: () => (${s.also})})` : t));
  const record = (s.record || ['edit', 'clip']).map((k) => `'${k}'`);
  return `for (const e of document.querySelectorAll('[id]')) window[e.id] = e;
__record(${record});
${s.script || ''}
;window.__texts = {
${texts.map((t, n) => `t${n}: () => __run(() => (${t})),`).join('\n')}
};
// ${JSON.stringify(s.html)}
`;
}

// One step in one engine. The point of a target is asked of that engine.
async function act(e, step, at) {
  const [kind, ...args] = step;
  const point = async (t) => {
    if (typeof t[0] === 'number') return t;
    const [sel, offset] = typeof t === 'string' ? [t] : t;
    const p = await e.eval(`__point(${JSON.stringify(sel)}${offset === undefined ? '' : `, ${offset}`})`);
    if (!p) throw new Error(`no place for ${JSON.stringify(t)}`);
    return p;
  };
  const click = async (t, count, mods = 0, button = 0) => {
    // A click of its own, not one more of the last ones.
    const since = Date.now() - (e.clicked || 0);
    if (since < 700) await new Promise((r) => setTimeout(r, 700 - since));
    e.clicked = Date.now();
    const [x, y] = await point(t);
    at.x = x;
    at.y = y;
    await e.mouse('move', x, y, 0, mods, 1);
    for (let i = 1; i <= count; i++) {
      await e.mouse('down', x, y, button, mods, i, true);
      await e.mouse('up', x, y, button, mods, i, true);
    }
  };
  switch (kind) {
    case 'click':
      return click(args[0], 1, args[1], args[2]);
    case 'double':
      return click(args[0], 2, args[1]);
    case 'triple':
      return click(args[0], 3, args[1]);
    case 'press': {
      // A press with a click count, which stays down.
      const [x, y] = await point(args[0]);
      at.x = x;
      at.y = y;
      const count = args[1] || 1;
      const since = Date.now() - (e.clicked || 0);
      if (since < 700) await new Promise((r) => setTimeout(r, 700 - since));
      e.clicked = Date.now();
      await e.mouse('move', x, y, 0, 0, 1);
      for (let i = 1; i <= count; i++) {
        await e.mouse('down', x, y, 0, args[2] || 0, i);
        if (i < count) await e.mouse('up', x, y, 0, args[2] || 0, i);
      }
      return;
    }
    case 'move': {
      // In steps, as a hand does.
      const [x, y] = await point(args[0]);
      const steps = args[1] || 5;
      const from = { ...at };
      for (let i = 1; i <= steps; i++) await e.mouse('move', from.x + ((x - from.x) * i) / steps, from.y + ((y - from.y) * i) / steps, 0, args[2] || 0, 1);
      at.x = x;
      at.y = y;
      return;
    }
    case 'release':
      return e.mouse('up', at.x, at.y, 0, args[0] || 0, args[1] || 1);
    case 'type':
      for (const c of args[0]) await e.key(c);
      return;
    case 'key':
      for (const k of args) await e.key(k);
      return;
    case 'keydown':
      return e.hold('down', args[0]);
    case 'keyup':
      return e.hold('up', args[0]);
    case 'wait': {
      if (e.dry) return;
      const until = Date.now() + args[0];
      while (Date.now() < until) {
        await new Promise((r) => setTimeout(r, 40));
        await e.rest();
      }
      return;
    }
    case 'eval':
      return e.eval(evaled(args[0]));
    default:
      throw new Error(`unknown step ${kind}`);
  }
}

async function play(e, s) {
  const out = [];
  const at = { x: 0, y: 0 };
  for (const step of s.steps) {
    const got = {};
    try {
      const value = await act(e, step, at);
      if (step[0] === 'eval') got.value = value ?? null;
      await e.rest();
      Object.assign(got, await e.eval(stateOf(s)));
    } catch (err) {
      got.failed = String(err.message || err).split('\n')[0];
    }
    out.push(got);
    if (got.failed) break;
  }
  return out;
}

if (a.emit) {
  fs.mkdirSync(a.emit, { recursive: true });
  // Compiled elements have one class, so every element has `value`, which is
  // undefined where a browser has none.
  const recorder = fs
    .readFileSync(RECORDER, 'utf8')
    .replace('(0, eval)(what.also)', 'what.also()')
    .replace("'value' in active &&", "'value' in active && active.value !== undefined &&");
  fs.writeFileSync(
    path.join(a.emit, 'recorder.js'),
    `${recorder}
window.__run = (f) => {
  const failed = (e) => (window.__answer = '@!' + String((e && e.message) || e));
  try {
    Promise.resolve(f()).then((v) => (window.__answer = '@@' + JSON.stringify(v === undefined ? null : v)), failed);
  } catch (e) {
    failed(e);
  }
};
`,
  );
  for (const [i, s] of all.entries()) fs.writeFileSync(path.join(a.emit, `s${i}.js`), await moduleOf(s));
  console.log(`${all.length} scenarios written`);
  process.exit(0);
}

const root = fs.mkdtempSync(path.join(process.env.TMPDIR || os.homedir(), 'editing-'));
const known = path.join(here, 'chromium.json');
const store = fs.existsSync(known) ? JSON.parse(fs.readFileSync(known, 'utf8')) : {};
const live = a.record || a.live;
const browser = live ? await Chromium.start() : null;
const results = [];

async function one(s) {
  const i = all.indexOf(s);
  const file = `s${i}.html`;
  const html = page(s);
  fs.writeFileSync(path.join(root, file), html);
  const id = `${s.area} ${s.name}`;
  let c = store[id];
  if (live) {
    const chromium = await Chromium.open(browser, pathToFileURL(path.join(root, file)).href);
    c = await play(chromium, s);
    await chromium.close();
    store[id] = c;
  }
  if (!a.bin) return;
  if (!c) return results.push({ id, steps: ['Chromium was not asked: run with --live'] });
  const native = new Native(root, file);
  if (a.compiled) native.texts = await textsOf(s);
  const k = await play(native, s);
  native.close();
  const steps = [];
  for (let j = 0; j < s.steps.length; j++) {
    const [x, y] = [c[j] || {}, k[j] || {}];
    for (const key of new Set([...Object.keys(x), ...Object.keys(y)])) {
      if (JSON.stringify(x[key]) !== JSON.stringify(y[key])) steps.push({ step: j, did: JSON.stringify(s.steps[j]).slice(0, 100), what: key, chromium: x[key], native: y[key] });
    }
  }
  results.push({ id, area: s.area, known: s.known, steps });
}

// The clipboard of the browser is one for all its pages, so those take turns.
const width = live ? 1 : Number(a.jobs || 4);
let next = 0;
await Promise.all(Array.from({ length: width }, async () => {
  while (next < wanted.length) {
    const i = next++;
    await one(wanted[i]);
  }
}));
await browser?.close();
if (a.keep) console.log(`pages in ${root}`);
else fs.rmSync(root, { recursive: true, force: true });
if (a.record) {
  const sorted = Object.fromEntries(Object.keys(store).filter((k) => names.has(k)).sort().map((k) => [k, store[k]]));
  fs.writeFileSync(known, `{\n${Object.entries(sorted).map(([k, v]) => `${JSON.stringify(k)}: [\n${v.map((x) => '  ' + JSON.stringify(x)).join(',\n')}\n]`).join(',\n')}\n}\n`);
}
if (a.bin) {
  results.sort((x, y) => (x.id < y.id ? -1 : 1));
  const areas = {};
  for (const r of results) {
    const t = (areas[r.area] ||= [0, 0]);
    t[1]++;
    if (r.steps.length === 0) t[0]++;
    else {
      console.log(`DIFF ${r.id}${r.known ? ` (known: ${r.known})` : ''}`);
      if (!a.short) for (const d of r.steps.slice(0, a.all ? 99 : 4)) console.log(typeof d === 'string' ? `  ${d}` : `  ${d.step} ${d.did} ${d.what}\n    c ${JSON.stringify(d.chromium)}\n    n ${JSON.stringify(d.native)}`);
    }
  }
  for (const [k, [same, n]] of Object.entries(areas)) console.log(`${k}: ${same} of ${n} the same`);
  fs.writeFileSync(path.join(a.out, 'editing.json'), JSON.stringify(results, null, 1));
  if (a.check && (!results.length || results.some((r) => r.steps.length))) process.exitCode = 1;
}
