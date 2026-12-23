// Builds the table of DOM and platform members that Krate's client code
// touches, with what the native script engine has for each.
//
//   node surface.mjs --bin <krate-headless> --examples <dist> --repo <repo root> --out SURFACE.md
//
// The universe is what Chromium exposes on the interfaces below. A member
// counts as used when its name occurs as a property access (or, for a
// global, as a bare name) in the corpus: the runtime, the hydration
// bootstrap the compiler emits, the component library, the docs theme, the
// native app client and the Preact build the islands ship. Matching is by
// name, so a common name (`value`, `length`) counts for every interface
// that has it: the table errs on the side of listing too much.
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { launch, parseArgs, serve } from '../../../krate-doc/tools/boxdiff/capture.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const a = parseArgs(process.argv.slice(2));
if (!a.bin || !a.examples || !a.repo || !a.out) {
  console.error('usage: surface.mjs --bin <krate-headless> --examples <dist> --repo <repo root> --out SURFACE.md');
  process.exit(2);
}
const notes = JSON.parse(fs.readFileSync(path.join(here, 'surface-notes.json'), 'utf8'));

const INTERFACES = `EventTarget Node CharacterData Text Comment DocumentFragment Document Element HTMLElement SVGElement
HTMLInputElement HTMLTextAreaElement HTMLSelectElement HTMLOptionElement HTMLButtonElement HTMLFormElement HTMLLabelElement
HTMLAnchorElement HTMLImageElement HTMLTemplateElement HTMLScriptElement HTMLLinkElement HTMLDialogElement HTMLDetailsElement
Event CustomEvent UIEvent MouseEvent PointerEvent KeyboardEvent InputEvent FocusEvent SubmitEvent
DOMTokenList CSSStyleDeclaration NodeList HTMLCollection NamedNodeMap Attr DOMRect TreeWalker Range DOMParser
MutationObserver ResizeObserver IntersectionObserver AbortController AbortSignal
URL URLSearchParams Headers Request Response ReadableStream TextEncoder TextDecoder FormData Blob
Storage History Location Navigator Clipboard Performance MediaQueryList Crypto Window`.split(/\s+/);

// How to get an instance of an interface, where members live on instances.
const SAMPLES = `({
  Window: () => window, Document: () => document, Location: () => location, History: () => history,
  Navigator: () => navigator, Clipboard: () => navigator.clipboard, Performance: () => performance,
  Storage: () => localStorage, Crypto: () => crypto, Element: () => document.body, HTMLElement: () => document.body,
  Node: () => document.body, EventTarget: () => document.body, Text: () => document.createTextNode(''),
  CharacterData: () => document.createTextNode(''), Comment: () => document.createComment(''),
  DocumentFragment: () => document.createDocumentFragment(), SVGElement: () => document.createElementNS('http://www.w3.org/2000/svg', 'g'),
  HTMLInputElement: () => document.createElement('input'), HTMLTextAreaElement: () => document.createElement('textarea'),
  HTMLSelectElement: () => document.createElement('select'), HTMLOptionElement: () => document.createElement('option'),
  HTMLButtonElement: () => document.createElement('button'), HTMLFormElement: () => document.createElement('form'),
  HTMLLabelElement: () => document.createElement('label'), HTMLAnchorElement: () => document.createElement('a'),
  HTMLImageElement: () => document.createElement('img'), HTMLTemplateElement: () => document.createElement('template'),
  HTMLScriptElement: () => document.createElement('script'), HTMLLinkElement: () => document.createElement('link'),
  HTMLDialogElement: () => document.createElement('dialog'), HTMLDetailsElement: () => document.createElement('details'),
  Event: () => new Event('x'), CustomEvent: () => new CustomEvent('x'), UIEvent: () => new UIEvent('x'),
  MouseEvent: () => new MouseEvent('x'), PointerEvent: () => new PointerEvent('x'), KeyboardEvent: () => new KeyboardEvent('x'),
  InputEvent: () => new InputEvent('x'), FocusEvent: () => new FocusEvent('x'), SubmitEvent: () => new SubmitEvent('x'),
  DOMTokenList: () => document.body.classList, CSSStyleDeclaration: () => document.body.style,
  NodeList: () => document.body.childNodes, HTMLCollection: () => document.body.children,
  NamedNodeMap: () => document.body.attributes, Attr: () => document.documentElement.attributes[0] || document.createAttribute('x'),
  DOMRect: () => document.body.getBoundingClientRect(), TreeWalker: () => document.createTreeWalker(document.body),
  Range: () => document.createRange(), DOMParser: () => new DOMParser(), MutationObserver: () => new MutationObserver(() => {}),
  ResizeObserver: () => new ResizeObserver(() => {}), IntersectionObserver: () => new IntersectionObserver(() => {}),
  AbortController: () => new AbortController(), AbortSignal: () => new AbortController().signal,
  URL: () => new URL('http://a/'), URLSearchParams: () => new URLSearchParams(), Headers: () => new Headers(),
  Request: () => new Request('/'), Response: () => new Response(''), ReadableStream: () => new ReadableStream(),
  TextEncoder: () => new TextEncoder(), TextDecoder: () => new TextDecoder(), FormData: () => new FormData(),
  Blob: () => new Blob([]), MediaQueryList: () => matchMedia('all'),
})`;

// In Chromium: the members of each interface (own names of the prototype
// chain up to the next listed interface, plus statics).
const UNIVERSE = `((names) => {
  const out = {};
  for (const name of names) {
    const I = window[name];
    if (typeof I !== 'function') continue;
    const members = new Set();
    if (name === 'Window') for (const k of Object.getOwnPropertyNames(window)) members.add(k);
    for (const k of Object.getOwnPropertyNames(I.prototype || {})) members.add(k);
    for (const k of Object.getOwnPropertyNames(I)) if (!['length', 'name', 'prototype', 'arguments', 'caller'].includes(k)) members.add(k);
    members.delete('constructor');
    out[name] = [...members].filter((k) => !/^(webkit|on)/.test(k) || k === 'onLine');
  }
  return out;
})`;

const PROBE = `((universe, samples) => {
  const out = {};
  for (const name of Object.keys(universe)) {
    const I = globalThis[name];
    let inst;
    try { inst = samples[name] ? samples[name]() : undefined; } catch (e) { inst = undefined; }
    out[name] = universe[name].filter((m) => {
      try {
        return (inst !== undefined && inst !== null && m in Object(inst)) || (typeof I === 'function' && (m in I || (I.prototype && m in I.prototype)));
      } catch (e) { return false; }
    });
  }
  return out;
})`;

function corpus(repo, dist) {
  const files = [];
  const add = (p) => fs.existsSync(p) && files.push(p);
  const walk = (dir, keep) => {
    if (!fs.existsSync(dir)) return;
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
      const p = path.join(dir, e.name);
      if (e.isDirectory()) walk(p, keep);
      else if (keep(p)) files.push(p);
    }
  };
  // Client modules only: the server side of the runtime is left out.
  const source = (p) => {
    const rel = path.relative(repo, p);
    return /\.(ts|tsx|js)$/.test(rel) && !/\.(test|spec)\.|\.d\.ts$|server|ssr|node-|handler-|cache|resp\.ts|og\.ts|jsx-types|request-context|region-wire|\/dev\//.test(rel);
  };
  walk(path.join(repo, 'packages/runtime/src'), source);
  walk(path.join(repo, 'packages/components/src'), source);
  walk(path.join(repo, 'packages/base-docs-theme/src'), source);
  add(path.join(repo, 'packages/app/src/client.ts'));
  for (const f of ['newhydrate.go', 'cssaria.js', 'legacyhas.go']) add(path.join(repo, 'packages/compiler/internal/renderer', f));
  add(path.join(repo, 'packages/compiler/internal/build/islands.go'));
  walk(path.join(dist, 'chunks'), (p) => /preact[^/]*\.js$/.test(p));
  return files;
}

const files = corpus(a.repo, a.examples);
const usedBy = new Map();
for (const file of files) {
  const text = fs.readFileSync(file, 'utf8');
  const label = path.relative(a.repo, file).startsWith('..') ? `dist/${path.basename(file)}` : path.relative(a.repo, file);
  const seen = new Set();
  for (const m of text.matchAll(/\.\s*([A-Za-z_$][\w$]*)|\b([A-Za-z_$][\w$]*)\b/g)) {
    const name = m[1] || m[2];
    const key = (m[1] ? '.' : '') + name;
    if (seen.has(key)) continue;
    seen.add(key);
    if (!usedBy.has(key)) usedBy.set(key, []);
    usedBy.get(key).push(label);
  }
}

const { server, port } = await serve(a.examples);
const browser = await launch();
const page = await browser.newPage();
await page.goto(`http://127.0.0.1:${port}/`);
const universe = await page.evaluate(`${UNIVERSE}(${JSON.stringify(INTERFACES)})`);
const chromiumVersion = browser.version();
await browser.close();
server.close();

const source = `${PROBE}(${JSON.stringify(universe)}, ${SAMPLES})`;
const run = spawnSync(a.bin, ['--root', a.examples, '--page', 'index.html'], { input: `eval (0,eval)(${JSON.stringify(source)})\nquit\n`, encoding: 'utf8', maxBuffer: 1 << 26 });
const reply = run.stdout.split('\n').find((l) => l.startsWith('ok ') || l.startsWith('err '));
if (!reply || !reply.startsWith('ok ')) throw new Error(`native probe failed: ${reply || run.stderr}`);
const present = JSON.parse(reply.slice(3));

const rows = [];
const totals = { implemented: 0, partial: 0, absent: 0, missing: 0, 'name only': 0 };
for (const name of INTERFACES) {
  if (!universe[name]) continue;
  for (const member of universe[name].sort()) {
    // A member of the window is used as a bare name or as window.x; any
    // other member as a property access.
    const users = name === 'Window' ? [...(usedBy.get(member) || []), ...(usedBy.get(`.${member}`) || [])] : usedBy.get(`.${member}`) || [];
    if (users.length === 0) continue;
    const key = `${name}.${member}`;
    let status = present[name] && present[name].includes(member) ? 'implemented' : 'missing';
    let note = '';
    if (notes.partial[key] && status === 'implemented') {
      status = 'partial';
      note = notes.partial[key];
    } else if (notes.name_only[key] && status === 'missing') {
      status = 'name only';
      note = notes.name_only[key];
    } else if (notes.absent[key] || notes.absent[`*.${member}`]) {
      note = notes.absent[key] || notes.absent[`*.${member}`];
      if (status === 'missing') status = 'absent';
    }
    totals[status]++;
    const where = [...new Set(users.map((u) => u.split('/').slice(0, 2).join('/')))].slice(0, 3).join(', ');
    rows.push(`| ${name} | \`${member}\` | ${status} | ${new Set(users).size} | ${where} | ${note} |`);
  }
}

const total = rows.length;
const md = `# The DOM and platform surface Krate's client code uses

Generated by \`tools/scriptdiff/surface.mjs\`; do not edit by hand. The notes
come from \`tools/scriptdiff/surface-notes.json\`.

- Universe: the members ${chromiumVersion ? `Chromium ${chromiumVersion}` : 'Chromium'} exposes on ${Object.keys(universe).length} interfaces
  (event handler attributes and \`webkit\` aliases left out).
- Corpus: ${files.length} files: the runtime's client modules, the hydration
  bootstrap and island loader the compiler emits, the component library, the
  docs theme, the native app client, and the Preact build of the islands.
- A member is listed when its name occurs in the corpus. Matching is by name,
  so the table over-counts: \`value\` is listed for every interface that has
  one, whether or not the code reads it there.
- Status: **implemented** (the native engine has the member), **partial** (it
  has it, with the limit in the note), **absent** (left out on purpose, see
  the note), **missing** (not there, no decision recorded), **name only** (the
  name matched something that is not this member).

| | Members |
| --- | --- |
| Used by the corpus | ${total} |
| Implemented | ${totals.implemented} |
| Partly implemented | ${totals.partial} |
| Deliberately absent | ${totals.absent} |
| Missing | ${totals.missing} |
| Name only (not this member) | ${totals['name only']} |

| Interface | Member | Status | Files | Where (first three) | Note |
| --- | --- | --- | --- | --- | --- |
${rows.join('\n')}
`;
fs.writeFileSync(a.out, md);
console.log(JSON.stringify({ total, ...totals }));
