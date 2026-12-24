// The fuzzer's driver. See README.md beside it.
//
//   node fuzz.mjs write <dir> <first seed> <count> [--loop] [--only=kind,...]
//   node fuzz.mjs node <dir>            what Node prints, to <dir>/node.txt
//   node fuzz.mjs run <dir> <fuzzrun> <out>   one process each, with limits
//   node fuzz.mjs compare <dir> <output of fuzzrun>
//   node fuzz.mjs narrow <dir> <out dir> <name>...   one program for each block
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { spawnSync } from 'node:child_process';
import { generate, source } from './gen.mjs';

process.env.TZ = 'UTC';
const prelude = fs.readFileSync(new URL('./prelude.js', import.meta.url), 'utf8');
const ROUNDS = 200;

export const hash = (lines) => {
  let h = 0x811c9dc5;
  for (const b of Buffer.from(lines.map((l) => l + '\n').join(''))) h = Math.imul(h ^ b, 0x01000193) >>> 0;
  return h;
};

async function runNode(code, round) {
  const out = [];
  const context = vm.createContext({ console: { log: (...s) => out.push(s.map(String).join(' ')), warn: (...s) => out.push('warn: ' + s.map(String).join(' ')), error: (...s) => out.push('error: ' + s.map(String).join(' ')) }, queueMicrotask });
  const idle = () => new Promise((ok) => setImmediate(ok));
  const report = (e) => out.push('uncaught ' + (e?.constructor?.name ?? e));
  vm.runInContext(prelude, context);
  try { vm.runInContext('"use strict";\n' + code, context, { timeout: 5000 }); } catch (e) { report(e); }
  await idle();
  if (!context.step) return out;
  const result = [];
  for (let r = 0; r < ROUNDS; r++) {
    out.length = 0;
    try { context.step(r); } catch (e) { report(e); }
    await idle();
    if (round === undefined) result.push(`round ${r} ${hash(out)}`);
    else if (r === round) return out;
  }
  return result;
}

const programs = (dir) => fs.readdirSync(dir).filter((f) => f.endsWith('.js') && f !== 'prelude.js').map((f) => f.slice(0, -3)).sort();

export function parse(text) {
  const all = new Map();
  let lines;
  for (const l of text.split('\n')) {
    if (l.startsWith('== ')) all.set(l.slice(3), (lines = []));
    else if (lines && l !== '') lines.push(l);
  }
  return all;
}

process.on('unhandledRejection', () => {});
const [command, dir, ...rest] = process.argv.slice(2);
if (command === 'write') {
  const [first, count] = rest.map(Number);
  const loop = rest.includes('--loop');
  // Blocks of these kinds alone, for a change that is about them.
  const only = rest.find((x) => x.startsWith('--only='))?.slice(7).split(',');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'prelude.js'), prelude);
  for (let seed = first; seed < first + count; seed++) {
    fs.writeFileSync(path.join(dir, `${loop ? 'l' : 'p'}${String(seed).padStart(5, '0')}.js`), source(generate(seed, loop, only)));
  }
} else if (command === 'node') {
  const round = process.env.ROUND === undefined ? undefined : Number(process.env.ROUND);
  let text = '';
  for (const name of rest.length ? rest : programs(dir)) {
    const out = await runNode(fs.readFileSync(path.join(dir, name + '.js'), 'utf8'), round);
    text += `== ${name}\n${out.join('\n')}\n`;
  }
  if (rest.length) process.stdout.write(text);
  else fs.writeFileSync(path.join(dir, 'node.txt'), text);
} else if (command === 'run') {
  const [exe, to] = rest;
  fs.writeFileSync(to, '');
  // With NOCOLLECT only what runs for rounds is worth a second look.
  for (const name of programs(dir).filter((n) => !process.env.NOCOLLECT || n.startsWith('l'))) {
    // A wrong loop or length must not take the machine with it.
    const r = spawnSync('sh', ['-c', 'ulimit -v 1500000; exec "$0" "$1"', exe, name], { timeout: 30000, maxBuffer: 1 << 26 });
    let text = r.stdout.toString();
    if (r.status !== 0) text += `\nrunner: ${r.signal ?? 'status ' + r.status} ${r.stderr.toString().split('\n')[0]}\n`;
    fs.appendFileSync(to, text.startsWith('== ') ? text : `== ${name}\n${text}`);
  }
} else if (command === 'compare') {
  const want = parse(fs.readFileSync(path.join(dir, 'node.txt'), 'utf8'));
  const got = parse(fs.readFileSync(rest[0], 'utf8'));
  let same = 0, differ = 0, missing = 0;
  for (const [name, a] of want) {
    const b = got.get(name);
    if (!b?.length) { missing++; continue; }
    // Lines of many bytes (a lone surrogate) read the same way on both sides.
    const clean = a.flatMap((l) => Buffer.from(l).toString().split('\n')).filter((l) => l !== '');
    let i = 0;
    while (i < clean.length && clean[i] === b[i]) i++;
    if (i === clean.length && b.length === clean.length) { same++; continue; }
    differ++;
    const block = clean.slice(0, i).findLast((l) => l.startsWith('#')) ?? '';
    console.log(`${name} ${block} line ${i}\n  node ${String(clean[i]).slice(0, 150)}\n  ours ${String(b[i]).slice(0, 150)}`);
  }
  const rounds = [...want.keys()].filter((n) => n.startsWith('l') && got.get(n)?.length).length;
  console.log(`${same} same, ${differ} differ, ${missing} not run (${rounds} of them ran for rounds)`);
} else if (command === 'narrow') {
  const [out, ...names] = rest;
  fs.mkdirSync(out, { recursive: true });
  fs.writeFileSync(path.join(out, 'prelude.js'), prelude);
  for (const name of names) {
    const p = generate(Number(name.slice(1)), name[0] === 'l');
    for (const i of p.blocks.keys()) fs.writeFileSync(path.join(out, `${name}-${i}.js`), source(p, [i]));
  }
}
