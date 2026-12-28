// Finds what Chromium resolves font families to on this machine and writes
// the font map krate-doc reads (--fonts), so both engines draw generic and
// substituted families with the same font files.
//
//   node fontprobe.mjs --out fonts.txt <dist dir>...
//
// Family names are collected from the font-family declarations and font
// custom properties in the CSS and HTML of the given directories.
import fs from 'node:fs';
import path from 'node:path';
import { launch } from './capture.mjs';

const GENERICS = ['serif', 'sans-serif', 'monospace', 'cursive', 'fantasy', 'system-ui'];
const KEYWORDS = new Set([...GENERICS, 'inherit', 'initial', 'unset', 'revert', 'ui-serif', 'ui-sans-serif', 'ui-monospace', 'ui-rounded', 'emoji', 'math', 'fangsong']);

function* walk(dir) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else if (/\.(css|html)$/.test(e.name)) yield p;
  }
}

function familiesIn(text, names, declared) {
  for (const m of text.matchAll(/@font-face\s*\{[^}]*?font-family:\s*["']?([^;"'}]+)/g)) declared.add(m[1].trim().toLowerCase());
  for (const m of text.matchAll(/(?:font-family|--[\w-]*font[\w-]*|font)\s*:\s*([^;{}]+)/g)) {
    for (let part of m[1].split(',')) {
      part = part.trim().replace(/!important$/, '').trim();
      const q = /^["'](.*)["']$/.exec(part);
      const name = q ? q[1] : part;
      if (!/^[\w][\w .-]*$/.test(name) || /^\d/.test(name)) continue;
      if (!q && /\b(var|calc|px|rem|em|bold|normal|italic)\b|\//.test(name)) continue;
      if (KEYWORDS.has(name.toLowerCase())) continue;
      names.add(name);
    }
  }
}

const args = process.argv.slice(2);
const outIndex = args.indexOf('--out');
const out = outIndex !== -1 ? args[outIndex + 1] : null;
const dirs = args.filter((a, i) => !a.startsWith('--') && i !== outIndex + 1);
if (!out || dirs.length === 0) {
  console.error('usage: fontprobe.mjs --out fonts.txt <dist dir>...');
  process.exit(2);
}

const names = new Set();
const declared = new Set();
for (const dir of dirs) for (const file of walk(dir)) familiesIn(fs.readFileSync(file, 'utf8'), names, declared);

const browser = await launch();
const page = await browser.newPage();
const probes = [];
for (const g of GENERICS) probes.push({ kind: 'generic', name: g, css: g });
for (const n of names) {
  // Two fallbacks: a name that resolves by itself gives the same font twice.
  probes.push({ kind: 'name', name: n, css: `"${n}", serif` });
  probes.push({ kind: 'name', name: n, css: `"${n}", monospace` });
}
await page.setContent(`<body>${probes.map((p, i) => `<span id="p${i}" style='font-family:${p.css}'>Hamburgefonstiv 0123</span>`).join('')}</body>`);
const cdp = await page.context().newCDPSession(page);
await cdp.send('DOM.enable');
await cdp.send('CSS.enable');
const { root } = await cdp.send('DOM.getDocument', { depth: 0 });
const used = [];
for (let i = 0; i < probes.length; i++) {
  const { nodeId } = await cdp.send('DOM.querySelector', { nodeId: root.nodeId, selector: `#p${i}` });
  const { fonts } = await cdp.send('CSS.getPlatformFontsForNode', { nodeId });
  fonts.sort((a, b) => b.glyphCount - a.glyphCount);
  used.push(fonts.length ? fonts[0].familyName : '');
}
const version = browser.version();
await browser.close();

const lines = [`# What Chromium ${version} resolves font families to on this machine.`, '# Written by fontprobe.mjs.'];
let i = 0;
for (const g of GENERICS) lines.push(`generic ${g} = ${used[i++]}`);
const missing = [];
for (const n of names) {
  const a = used[i++];
  const b = used[i++];
  if (a !== b) missing.push(n);
  else if (a.toLowerCase() !== n.toLowerCase()) lines.push(`alias ${n} = ${a}`);
  else lines.push(`# installed: ${n}`);
}
lines.push(`# not installed (${missing.length}): ${missing.join(', ')}`);
lines.push(`# declared by @font-face in the scanned files: ${[...declared].join(', ')}`);
fs.writeFileSync(out, lines.join('\n') + '\n');
console.error(`fontprobe: ${names.size} names, ${lines.filter((l) => l.startsWith('alias')).length} aliases`);
