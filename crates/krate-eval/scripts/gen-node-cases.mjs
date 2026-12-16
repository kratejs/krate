// Generates crates/krate-eval/tests/fixtures/node_cases.json: a corpus of
// expressions with the result Node.js produces for each, as a typed
// serialization of the value or the thrown error. The Rust differential test
// (tests/node_differential.rs) evaluates every case and requires the
// evaluator to decline or match exactly.
//
//   node crates/krate-eval/scripts/gen-node-cases.mjs
//
// The script re-executes itself with TZ=UTC: the build evaluates local time
// as UTC. Date.now() and `new Date()` read a fixed clock, which the Rust test
// uses as its build clock.
//
// Free identifiers in extracted component code are bound to poison proxies
// that throw on any use, so a case whose result depends on them expects the
// evaluator to decline (or to carry the unknown value through untouched).
// JSX is replaced by an opaque marker: the evaluator keeps JSX lazy.

import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import vm from 'node:vm'
import { createRequire } from 'node:module'
import { fileURLToPath } from 'node:url'

if (process.env.TZ !== 'UTC' || !process.env.KRATE_EVAL_GEN_CHILD) {
  const r = spawnSync(process.execPath, [fileURLToPath(import.meta.url), ...process.argv.slice(2)], {
    stdio: 'inherit',
    env: { ...process.env, TZ: 'UTC', LANG: 'en_US.UTF-8', LC_ALL: 'en_US.UTF-8', KRATE_EVAL_GEN_CHILD: '1' },
  })
  process.exit(r.status ?? 1)
}

const here = path.dirname(fileURLToPath(import.meta.url))
const crateDir = path.resolve(here, '..')
const repo = path.resolve(crateDir, '../..')
const outFile = path.join(crateDir, 'tests/fixtures/node_cases.json')

// The fixed build clock: 2026-12-12T15:30:45.123Z.
const CLOCK = Date.UTC(2026, 11, 12, 15, 30, 45, 123)

function loadTypeScript() {
  const require = createRequire(path.join(repo, 'package.json'))
  try {
    return require('typescript')
  } catch {}
  const pnpm = path.join(repo, 'node_modules/.pnpm')
  const dirs = fs.readdirSync(pnpm).filter((d) => /^typescript@5\./.test(d)).sort()
  if (!dirs.length) throw new Error('typescript 5 not found under node_modules/.pnpm')
  // oxlint-disable-next-line import/no-dynamic-require -- the TypeScript path is discovered at run time
  return require(path.join(pnpm, dirs[dirs.length - 1], 'node_modules/typescript'))
}
const ts = loadTypeScript()

// Fixed clock in this realm.
const RealDate = Date
function FixedDate(...args) {
  if (!new.target) return new RealDate(CLOCK).toString()
  return args.length === 0 ? new RealDate(CLOCK) : new RealDate(...args)
}
FixedDate.prototype = RealDate.prototype
FixedDate.now = () => CLOCK
FixedDate.UTC = RealDate.UTC
FixedDate.parse = RealDate.parse
Object.defineProperty(FixedDate, 'name', { value: 'Date' })
Object.defineProperty(FixedDate, 'length', { value: 7 })
Object.defineProperty(RealDate.prototype, 'constructor', { value: FixedDate, writable: true, configurable: true })
globalThis.Date = FixedDate

// Poison values stand in for unknown inputs.
class Poison extends Error {}
const poisons = new WeakSet()
const trap = () => {
  throw new Poison('poison')
}
const poisonHandler = {}
for (const k of ['get', 'set', 'has', 'deleteProperty', 'ownKeys', 'apply', 'construct', 'getPrototypeOf',
  'setPrototypeOf', 'defineProperty', 'getOwnPropertyDescriptor', 'isExtensible', 'preventExtensions']) {
  poisonHandler[k] = trap
}
function makePoison() {
  const p = new Proxy(function () {}, poisonHandler)
  poisons.add(p)
  return p
}
const JSX = Symbol('jsx')
globalThis.__jsx = () => Object.freeze({ [JSX]: true })
// Math.random is nondeterministic: it is an unknown input.
Math.random = () => {
  throw new Poison('poison')
}
globalThis.__poison = makePoison

// Typed serialization, mirrored by the Rust test.
function ser(v, stack = []) {
  if (poisons.has(v)) return { t: 'poison' }
  switch (typeof v) {
    case 'undefined':
      return { t: 'undefined' }
    case 'boolean':
      return { t: 'bool', v }
    case 'number':
      return { t: 'number', v: Object.is(v, -0) ? '-0' : String(v) }
    case 'string':
      return v.isWellFormed() ? { t: 'string', v } : { t: 'string', u16: [...v].map((c) => c.charCodeAt(0)) }
    case 'bigint':
      return { t: 'bigint', v: String(v) }
    case 'symbol':
      return { t: 'other', tag: 'symbol' }
    case 'function':
      return { t: 'function' }
  }
  if (v === null) return { t: 'null' }
  if (stack.includes(v)) return { t: 'cycle' }
  if (stack.length > 40) throw new Error('too deep')
  stack = [...stack, v]
  if (v[JSX]) return { t: 'jsx' }
  const props = (skipIndex) =>
    Object.keys(v)
      .filter((k) => !(skipIndex && /^(0|[1-9][0-9]*)$/.test(k) && Number(k) < 2 ** 32 - 1))
      .map((k) => [k, ser(v[k], stack)])
  if (Array.isArray(v)) {
    const items = []
    for (let i = 0; i < v.length; i++) items.push(i in v ? ser(v[i], stack) : { t: 'hole' })
    return { t: 'array', items, props: props(true) }
  }
  if (v instanceof Map) return { t: 'map', entries: [...v].map(([a, b]) => [ser(a, stack), ser(b, stack)]) }
  if (v instanceof Set) return { t: 'set', items: [...v].map((a) => ser(a, stack)) }
  if (v instanceof RealDate) return { t: 'date', v: ser(v.getTime()).v }
  if (v instanceof RegExp) return { t: 'regexp', source: v.source, flags: v.flags, lastIndex: ser(v.lastIndex) }
  if (v instanceof Error) return { t: 'error', name: ser(v.name, stack), message: ser(v.message, stack) }
  const tag = Object.prototype.toString.call(v)
  const proto = Object.getPrototypeOf(v)
  if (tag !== '[object Object]') return { t: 'other', tag }
  const kind = proto === Object.prototype ? 'object' : proto === null ? 'null' : 'other'
  return { t: 'object', proto: kind, props: props(false) }
}

// TS -> JS with JSX replaced by an opaque marker call.
function jsxToMarker(ctx) {
  const f = ctx.factory
  const visit = (node) => {
    if (ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node) || ts.isJsxFragment(node)) {
      return f.createCallExpression(f.createIdentifier('__jsx'), undefined, [])
    }
    return ts.visitEachChild(node, visit, ctx)
  }
  return (sf) => ts.visitNode(sf, visit)
}

function toJs(src, statements = false) {
  const diag = []
  const out = ts.transpileModule(statements ? src : `__result = (${src}\n);`, {
    compilerOptions: { target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext, jsx: ts.JsxEmit.Preserve },
    fileName: 'case.tsx',
    reportDiagnostics: true,
    transformers: { before: [jsxToMarker] },
  })
  for (const d of out.diagnostics ?? []) diag.push(d)
  if (diag.length) return null
  return out.outputText.replace(/^export \{\};?\s*$/m, '')
}

// Host globals the evaluator does not model are unknown inputs too; binding
// them to poison also keeps extracted code from starting timers here.
const HOST = ['setTimeout', 'setInterval', 'setImmediate', 'clearTimeout', 'clearInterval', 'queueMicrotask', 'fetch',
  'process', 'require', 'console', 'globalThis', 'window', 'document', 'navigator', 'localStorage', 'sessionStorage',
  'structuredClone', 'Promise', 'crypto', 'performance', 'Intl', 'Buffer', 'URL', 'URLSearchParams', 'Symbol', 'Reflect',
  'Proxy', 'WeakMap', 'WeakSet', 'WeakRef', 'eval', 'Function', 'requestAnimationFrame', 'location', 'history',
  'customElements', 'matchMedia', 'getComputedStyle', 'alert', 'addEventListener', 'Iterator', 'Atomics',
  'SharedArrayBuffer', 'ArrayBuffer', 'DataView', 'Uint8Array', 'Int32Array', 'Float64Array', 'TextEncoder', 'TextDecoder']

// Evaluates one case. Returns the expectation, or null to drop the case.
function run(src, bind = {}, prelude = '', fill = null) {
  const js = toJs(src)
  if (js == null) return null
  const pre = prelude ? toJs(prelude, true) : ''
  if (pre == null) return null
  const poisoned = HOST.filter((h) => new RegExp(`(^|[^\\w$.])${h}\\b`).test(js) && !(h in bind))
  for (let attempt = 0; attempt < 12; attempt++) {
    const decls = [
      ...Object.keys(bind).map((k) => `const ${k} = __bind[${JSON.stringify(k)}];`),
      ...poisoned.map((k) => `const ${k} = ${fill ?? '__poison()'};`),
    ].join('\n')
    const code = `(function () { "use strict";\n${decls}\n${pre}\nlet __result;\n${js}\nreturn __result; })()`
    globalThis.__bind = structuredClone(bind)
    try {
      const v = vm.runInThisContext(code, { timeout: 2000 })
      return { poisoned, expect: { ok: ser(v) } }
    } catch (e) {
      if (e instanceof Poison) return { poisoned, expect: { poison: true } }
      if (e instanceof ReferenceError) {
        const m = /^(\S+) is not defined$/.exec(e.message)
        if (m && !poisoned.includes(m[1]) && !(m[1] in bind) && /^[A-Za-z_$][\w$]*$/.test(m[1])) {
          poisoned.push(m[1])
          continue
        }
      }
      if (e && e.code === 'ERR_SCRIPT_EXECUTION_TIMEOUT') return null
      if (e instanceof SyntaxError && /Unexpected|Invalid|Missing|Illegal|Unterminated|reserved/.test(e.message) && attempt === 0 && !String(src).includes('RegExp') && !String(src).includes('JSON') && !String(src).includes('BigInt')) {
        // A parse error of the wrapper means the snippet is not an expression.
        try {
          // oxlint-disable-next-line eslint/no-new -- constructing the script is the syntax check
          new vm.Script(code)
        } catch {
          return null
        }
      }
      try {
        return { poisoned, expect: { throw: ser(e) } }
      } catch {
        return null
      }
    }
  }
  return null
}

const cases = []
const seen = new Set()
const goDisagreements = []
function add(cat, src, bind, prelude) {
  const key = cat + '\u0000' + src + '\u0000' + JSON.stringify(bind ?? {}) + '\u0000' + (prelude ?? '')
  if (seen.has(key)) return
  seen.add(key)
  const r = run(src, bind ?? {}, prelude ?? '')
  if (!r) return
  const c = { cat, src, expect: r.expect }
  if (prelude) c.module = prelude
  // Bindings are stored as JSON text so key order survives any JSON reader.
  if (bind && Object.keys(bind).length) c.bind = Object.fromEntries(Object.entries(bind).map(([k, v]) => [k, JSON.stringify(v)]))
  if (r.expect.poison) c.depends = true
  if (r.poisoned.length) {
    c.unknown = r.poisoned
    // The result depends on the unknown inputs when other values for them
    // change it (a proxy compared with === never traps).
    const base = JSON.stringify(r.expect)
    // Literals of the source are likely comparison targets.
    const lits = [...new Set(src.match(/"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|\b\d+(?:\.\d+)?\b/g))].slice(0, 8)
    const fills = ['0', '"wide"', 'undefined', '[]', 'true', '({})', ...lits]
    const depends = r.expect.poison || fills.some((fill) => {
      const alt = run(src, bind ?? {}, prelude ?? '', fill)
      return !alt || JSON.stringify(alt.expect) !== base
    })
    if (depends) c.depends = true
  }
  cases.push(c)
  return r
}

// 1. Expressions extracted from real components.

const DICT = {
  items: [
    { id: 1, name: 'Alpha', label: 'Alpha', title: 'First post', done: false, href: '/a', price: 9.5, count: 2, tags: ['x'] },
    { id: 2, name: 'Beta', label: 'Beta', title: 'Second & more', done: true, href: '/b', price: 12, count: 0, tags: [] },
    { id: 3, name: 'Gamma', label: 'Gamma', title: '<Third>', done: false, href: '/c', price: 0.1, count: 7, tags: ['y', 'z'] },
  ],
  props: { title: 'Hello', name: 'World', count: 3, class: 'card', className: 'btn', label: 'Label', variant: 'primary', size: 'md', disabled: false, href: '/docs/', id: 'p1', items: [1, 2, 3] },
  count: 3, name: 'World', title: 'Hello <b>', label: 'Label', value: 'val', index: 1, i: 2, n: 5, id: 'id-1',
  href: '/docs/', text: 'Some text here', variant: 'primary', size: 'md', open: true, active: false,
  disabled: false, className: 'btn', user: { name: 'Ada', email: 'ada@example.com', age: 36, roles: ['admin'] },
  todos: [{ id: 1, text: 'Write', done: true }, { id: 2, text: 'Test', done: false }],
  posts: [{ title: 'Intro', slug: 'intro', date: '2024-03-05', tags: ['a', 'b'], draft: false }, { title: 'Next', slug: 'next', date: '2024-11-03', tags: [], draft: true }],
  tags: ['a', 'b', 'c'], links: [{ href: '/', label: 'Home' }, { href: '/docs', label: 'Docs' }],
  theme: 'dark', lang: 'en', url: 'https://krate.js.org/docs', path: '/docs/intro', slug: 'intro',
  date: '2024-03-05T10:00:00Z', message: 'hi', error: null, loading: false, list: [1, 2, 3],
  rows: [[1, 2], [3, 4]], step: 1, total: 42, page: 2, pages: 10, data: { a: 1, b: [1, 2], c: { d: 'e' } },
  options: [{ value: 'a', label: 'A' }, { value: 'b', label: 'B' }], selected: 'b', query: 'al', min: 0, max: 10,
  status: 'ok', type: 'button', color: 'red', description: 'A description.', children: 'kids', key: 'k1',
  item: { id: 9, name: 'Item', price: 3.25, tags: ['t'] }, entry: { data: { title: 'T', date: '2024-01-02' }, slug: 's' },
  level: 2, depth: 1, width: 320, height: 200, src: '/img.png', alt: 'Alt', format: 'webp',
}

function* files(dir) {
  if (!fs.existsSync(dir)) return
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    if (['node_modules', 'dist', '.krate'].includes(e.name)) continue
    const p = path.join(dir, e.name)
    if (e.isDirectory()) yield* files(p)
    else if (/\.(tsx|ts|jsx|js|mjs)$/.test(e.name) && !e.name.endsWith('.d.ts')) yield p
  }
}

const roots = ['examples/src', 'packages/web/src', 'packages/components/src', 'packages/compiler/internal/build/testdata/reactdiff']
const extracted = []
for (const root of roots) {
  for (const file of [...files(path.join(repo, root))].sort()) {
    const text = fs.readFileSync(file, 'utf8')
    const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    const local = []
    const visit = (node) => {
      let expr = null
      if (ts.isVariableDeclaration(node) && node.initializer && node.parent && (node.parent.flags & ts.NodeFlags.Const)) expr = node.initializer
      else if (ts.isJsxExpression(node) && node.expression) expr = node.expression
      else if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression) && ['map', 'filter', 'reduce', 'join', 'find', 'some', 'every', 'slice', 'sort', 'flatMap'].includes(node.expression.name.text)) expr = node
      else if (ts.isTemplateExpression(node) || ts.isConditionalExpression(node) || ts.isBinaryExpression(node)) expr = node
      if (expr) {
        const t = expr.getText(sf)
        if (t.length > 0 && t.length <= 600 && !/\bawait\b|\byield\b|\bimport\(/.test(t)) local.push(t)
      }
      ts.forEachChild(node, visit)
    }
    visit(sf)
    extracted.push(...local)
  }
}
const uniq = [...new Set(extracted)]
let componentCount = 0
for (const src of uniq) {
  const r = add('component', src)
  if (!r) continue
  componentCount++
  const bind = {}
  for (const name of r.poisoned) if (name in DICT) bind[name] = DICT[name]
  if (Object.keys(bind).length) add('component-bound', src, bind)
}

// 2. Go jsvalue's differential list. Node wins where Go's expectation differs.

function goUnquote(s) {
  return JSON.parse(s.replace(/\\U([0-9a-fA-F]{8})/g, (_, h) => {
    const cp = parseInt(h, 16)
    return String.fromCodePoint(cp).split('').map((c) => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0')).join('')
  }).replace(/\\x([0-9a-fA-F]{2})/g, '\\u00$1'))
}
const goDir = path.join(repo, 'packages/compiler/internal/jsvalue')
const goStr = String.raw`"(?:[^"\\]|\\.)*"`
const goRe = new RegExp(String.raw`\{(${goStr}),\s*(${goStr})\}`, 'g')
for (const f of ['differential_node_test.go', 'differential_node_data_test.go']) {
  const text = fs.readFileSync(path.join(goDir, f), 'utf8')
  for (const m of text.matchAll(goRe)) {
    let src, want
    try {
      src = goUnquote(m[1])
      want = goUnquote(m[2])
    } catch {
      continue
    }
    const r = add('go-jsvalue', src)
    if (!r) continue
    const e = r.expect
    let nodeStr
    try {
      nodeStr = e.ok ? String(vm.runInThisContext(`(function(){"use strict"; return (${src}\n)})()`)) : null
    } catch {
      nodeStr = null
    }
    if (nodeStr !== null && nodeStr !== want) goDisagreements.push({ src, go: want, node: nodeStr })
  }
}
try {
  const { exprs } = await import(path.join(goDir, 'testdata/node-cases/cases.mjs'))
  for (const src of exprs) add('go-jsvalue', src)
} catch (e) {
  console.error('skipping cases.mjs:', e.message)
}

// 3. Operators and builtins over edge values.

const VALUES = ['0', '-0', '1', '-1', '1.5', '-2.5', 'NaN', 'Infinity', '-Infinity', '2**53', '1e21', '1e-7', '0.1',
  '""', '"0"', '"1"', '" 12 "', '"abc"', '"1e3"', '"0x10"', '"\\u00e9"', '"\\ud83d\\ude00"', 'null', 'undefined',
  'true', 'false', '[]', '[1]', '[1,2]', '({})', '10n', '-3n']
const BIN_VALUES = ['0', '-0', '1', '-1', '1.5', 'NaN', 'Infinity', '-Infinity', '""', '"1"', '" 12 "', '"abc"', '"\\u00e9"',
  'null', 'undefined', 'true', '[1,2]', '({})', '10n']
const BINOPS = ['+', '-', '*', '/', '%', '**', '==', '===', '!=', '!==', '<', '<=', '>', '>=', '&', '|', '^', '<<', '>>', '>>>', '&&', '||', '??']
for (const op of BINOPS) for (const a of BIN_VALUES) for (const b of BIN_VALUES) add('operators', `(${a}) ${op} (${b})`)
for (const op of ['-', '+', '!', '~', 'typeof ', 'void ']) for (const a of VALUES) add('operators', `${op}(${a})`)
for (const a of VALUES) {
  add('operators', `String(${a})`)
  add('operators', `Number(${a})`)
  add('operators', `Boolean(${a})`)
  add('operators', `\`\${${a}}\``)
  add('operators', `[${a}].join()`)
  add('operators', `${a} in {a:1}`)
}

// Deterministic PRNG for number formatting.
let seed = 0x9E3779B9
function rnd() {
  seed |= 0
  seed = (seed + 0x6D2B79F5) | 0
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
  t ^= t + Math.imul(t ^ (t >>> 7), 61 | t)
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
// oxlint-disable-next-line eslint/no-loss-of-precision -- the rounded literal is the input under test
const nums = [0, -0, 1, -1, 0.5, 1.005, 1.45, 2.5, -2.5, 123.456, 0.000001234, 1e-7, 1e21, 1e20, 123456789.987654321,
  2 ** 53, 2 ** 53 + 2, 5e-324, 1.7976931348623157e308, 0.1 + 0.2, 1 / 3, 2 / 3, 100, 1e6, 299792458, 4.35, 8.345, 1.255]
for (let i = 0; i < 160; i++) {
  const kind = i % 4
  let x
  if (kind === 0) x = (rnd() - 0.5) * 10 ** Math.floor(rnd() * 40 - 20)
  else if (kind === 1) x = Math.round(rnd() * 1e6) / 10 ** Math.floor(rnd() * 6)
  else if (kind === 2) {
    const buf = new DataView(new ArrayBuffer(8))
    buf.setUint32(0, Math.floor(rnd() * 2 ** 32))
    buf.setUint32(4, Math.floor(rnd() * 2 ** 32))
    x = buf.getFloat64(0)
    if (!Number.isFinite(x)) continue
  } else x = Math.floor(rnd() * 2 ** 31) * (rnd() < 0.5 ? -1 : 1)
  nums.push(x)
}
const lit = (x) => (Object.is(x, -0) ? '(-0)' : x < 0 ? `(${x})` : `(${x})`)
for (const x of nums) {
  add('numbers', `String(${lit(x)})`)
  for (const r of [2, 3, 7, 16, 36]) add('numbers', `${lit(x)}.toString(${r})`)
  for (const k of [0, 1, 2, 5, 20]) add('numbers', `${lit(x)}.toFixed(${k})`)
  for (const p of [1, 2, 6, 21]) add('numbers', `${lit(x)}.toPrecision(${p})`)
  for (const k of [undefined, 0, 3, 20]) add('numbers', `${lit(x)}.toExponential(${k ?? ''})`)
  add('numbers', `Number(String(${lit(x)})) === ${lit(x)}`)
  add('numbers', `parseFloat("${String(x)}xyz")`)
}
for (const s of ['""', '" "', '"12px"', '"0x1F"', '"0b101"', '"0o17"', '"-0x10"', '"1_000"', '".5"', '"5."', '"."', '"+.5e-2"',
  '"Infinity"', '"-Infinity"', '"infinity"', '"1e1000"', '"\\u00a01\\ufeff"', '"\\n42\\t"', '"123456789012345678901234567890"',
  '"9007199254740993"', '"0.1e-400"', '"0x"', '"1e"', '"e1"', '"--1"']) {
  add('numbers', `Number(${s})`)
  add('numbers', `parseInt(${s})`)
  add('numbers', `parseInt(${s}, 16)`)
  add('numbers', `parseFloat(${s})`)
}
for (const [a, b] of [[2, 10], [2, -1], [2, 0.5], [10, -5], [3, 3], [1.5, 2], [-2, 3], [-8, 1 / 3], [0, -1], [-0, -1], [-0, 3],
  [1, Infinity], [-1, -Infinity], [Infinity, -2], [-Infinity, 3], [NaN, 0], [7, 20], [10, 21], [2, 1023], [2, 1024], [2, -1074], [0.1, 2], [9, 0.5]]) {
  add('numbers', `(${Object.is(a, -0) ? '-0' : a}) ** (${b})`)
  add('numbers', `Math.pow(${Object.is(a, -0) ? '-0' : a}, ${b})`)
}
for (const f of ['abs', 'ceil', 'floor', 'round', 'trunc', 'sign', 'sqrt', 'fround', 'clz32', 'sin', 'cos', 'exp', 'log', 'cbrt', 'atan']) {
  for (const x of ['0', '-0', '0.5', '-0.5', '2.5', '-2.5', '1.4999999999999998', '0.49999999999999994', '-1e-300', '4503599627370497', 'NaN', 'Infinity', '"3"', 'null', '[]', '2']) {
    add('builtins', `Math.${f}(${x})`)
  }
}
for (const args of ['', '1', '1, 2', '3, 4', '-0, 0', '0, -0', 'NaN, 1', '1, "5", 3', '[], [2]', '1e308, 1e308', 'Infinity, NaN', '3, 4, 12']) {
  add('builtins', `Math.max(${args})`)
  add('builtins', `Math.min(${args})`)
  add('builtins', `Math.hypot(${args})`)
  add('builtins', `Math.imul(${args})`)
}

// 4. Strings and unicode.

const STRS = ['""', '"abc"', '"Hello, World"', '"a-b_c d"', '"  pad  "', '"\\u00e9t\\u00e9"', '"\\ud83d\\ude00x\\ud83d\\ude00"',
  '"stra\\u00dfe"', '"\\u03a3\\u03b1\\u03c3"', '"\\u0130I\\u0131i"', '"aaa"', '"a,b,,c"', '"\\n\\t x \\u3000"', '"ﬀ"', '"İstanbul"']
const STR_CALLS = ['length', 'at(0)', 'at(-1)', 'charAt(1)', 'charCodeAt(0)', 'codePointAt(0)', 'codePointAt(1)', 'slice(1)', 'slice(-2)',
  'slice(1, -1)', 'substring(2, 0)', 'substr(-3, 2)', 'toUpperCase()', 'toLowerCase()', 'trim()', 'trimStart()', 'trimEnd()',
  'padStart(8, "*")', 'padEnd(8, "-=")', 'padStart(6, "\\ud83d\\ude00")', 'repeat(2)', 'split("")', 'split(",")', 'split("a")', 'split()',
  'split("", 2)', 'indexOf("a")', 'lastIndexOf("a")', 'includes("b")', 'startsWith("a")', 'endsWith("c")', 'replace("a", "[$&]")',
  'replaceAll("a", "$$")', 'replace("", "_")', 'replaceAll("", "_")', 'concat(1, null)', 'normalize()', '[0]', '[1]', '[2]',
  'isWellFormed()', '[Symbol.iterator] === undefined', 'localeCompare("b")', 'search("b")', 'match("a")', 'toString()']
for (const s of STRS) for (const c of STR_CALLS) add('strings', `${s}${c.startsWith('[') ? '' : '.'}${c}`)
for (const s of STRS) {
  add('strings', `[...${s}]`)
  add('strings', `Array.from(${s})`)
  add('strings', `${s} < "b"`)
  add('strings', `encodeURIComponent(${s})`)
  add('strings', `encodeURI(${s} + "/?#")`)
  add('strings', `JSON.stringify(${s})`)
}
for (const s of ['"%E2%82%AC"', '"%"', '"%zz"', '"%C3"', '"%3B%2F"', '"%F0%9F%98%80"', '"a%20b"', '"%ED%A0%80"']) {
  add('strings', `decodeURIComponent(${s})`)
  add('strings', `decodeURI(${s})`)
}
for (const args of ['72, 105', '0xd83d, 0xde00', '0xd83d', '65.7, -1', '']) add('strings', `String.fromCharCode(${args})`)
for (const args of ['128512', '65, 66', '-1', '1.5', '0x110000', '0xd800']) add('strings', `String.fromCodePoint(${args})`)
add('strings', 'String.raw`a\\nb${1+1}c`')
add('strings', 'String.raw({ raw: ["x", "y", "z"] }, 1, 2, 3)')

// 5. Regular expressions.

const REGEXES = ['/a/', '/a/g', '/(\\d+)-(\\d+)/', '/(?<y>\\d{4})-(?<m>\\d\\d)/', '/\\s+/g', '/[^a-z0-9]+/gi', '/^\\w/', '/./gu',
  '/./g', '/(a)|(b)/g', '/x*/g', '/\\bfoo\\b/', '/(\\d)(?=(\\d{3})+$)/g', '/[\\u{1F600}]/u', '/a/y', '/(?:)/g', '/$/gm', '/^/gm',
  '/(?<=\\$)\\d+/', '/\\p{Lu}/gu', '/[a-z]/gi']
const RSTRS = ['"abc"', '"2024-03-05 and 1999-12-31"', '"  a  b  "', '"Hello World foo"', '"1234567"', '"a\\nb\\nc"', '"\\ud83d\\ude00a\\ud83d\\ude00"', '""', '"$42 or $7"', '"ABab"']
for (const re of REGEXES) {
  add('regex', `${re}.source`)
  add('regex', `${re}.flags`)
  add('regex', `String(${re})`)
  for (const s of RSTRS) {
    add('regex', `${re}.test(${s})`)
    add('regex', `${re}.exec(${s})`)
    add('regex', `${s}.match(${re})`)
    add('regex', `${s}.replace(${re}, "[$&|$1|$<y>]")`)
    add('regex', `${s}.replace(${re}, (m, ...a) => "<" + m + ":" + a.length + ">")`)
    add('regex', `${s}.split(${re})`)
    add('regex', `${s}.search(${re})`)
    if (re.endsWith('g') || re.endsWith('gu') || re.endsWith('gi') || re.endsWith('gm')) {
      add('regex', `[...${s}.matchAll(${re})].map(m => m.index + ":" + m[0])`)
      add('regex', `${s}.replaceAll(${re}, "_")`)
    }
  }
}
for (const [p, f] of [['a', ''], ['(', ''], ['a', 'gg'], ['a', 'x'], ['[', ''], ['a{2,1}', ''], ['\\p{Lu}', 'u'], ['(?<n>a)(?<n>b)', ''],
  ['a/b', ''], ['\\n', ''], ['\n', ''], ['', 'g'], ['[/]', ''], ['a', 'uv'], ['\\u{61}', 'u'], ['\\u{61}', ''], ['(?i:a)', ''], ['\\k<x>', '']]) {
  const ps = JSON.stringify(p)
  const fs2 = JSON.stringify(f)
  add('regex', `new RegExp(${ps}, ${fs2}).source`)
  add('regex', `new RegExp(${ps}, ${fs2}).test("xaAx")`)
  add('regex', `String(new RegExp(${ps}, ${fs2}))`)
}
add('regex', '(() => { const r = /a/g; r.test("aa"); const i = r.lastIndex; r.test("aa"); return [i, r.lastIndex, r.test("aa"), r.lastIndex]; })()')
add('regex', '/^(a|aa){5}b$/.test("aaaaaaa")')
add('regex', '/^(?:(a|aa){2}){2,4}b$/.test("aaaaaaa")')
add('regex', '"x".replace(/x/, "$0$1$01$10$$")')
add('regex', '"abc".replace(/(?<l>b)/, "[$<l>][$<nope>]")')

// 6. JSON.

for (const v of ['{a:1,b:[1,"x",null,true]}', '[undefined, () => 1, NaN, -0, Infinity]', '{a: undefined, b: 1}', '"\\u2028\\u0007\\"\\\\"',
  'new Date(0)', '{toJSON() { return 5 }}', '[new Map([[1,2]]), new Set([1])]', '{ "": 1, "1": 2, b: 3, 0: 4 }', '[[[[]]]]', '/re/g',
  'Object.create(null)', '{d: new Date(NaN)}', '1n', 'Symbol("x")']) {
  add('json', `JSON.stringify(${v})`)
  add('json', `JSON.stringify(${v}, null, 2)`)
  add('json', `JSON.stringify(${v}, null, "--")`)
}
add('json', 'JSON.stringify({a:1,b:{c:2}}, ["b", "c"])')
add('json', 'JSON.stringify({a:1,b:[1,2]}, (k, v) => typeof v === "number" ? v * 10 : v)')
add('json', '(() => { let a = "x"; for (let i = 0; i < 5; i++) a = [a, a]; return JSON.stringify(a); })()')
add('json', '(() => { const a = []; a.push(a); return JSON.stringify(a); })()')
for (const t of ['{"a":[1,2,{"b":null}],"c":"\\u00e9"}', '[1,]', '{"a":1,"a":2}', '"\\ud83d\\ude00"', '"\\ud800"', ' 1 ', '01', '-0', '1e400',
  '{"__proto__": 5}', 'tru', '"\\x41"', '[1, 2', '"a\\tb"', '{"b":1,"a":2,"1":3}']) {
  add('json', `JSON.parse(${JSON.stringify(t)})`)
}

// 7. Dates around the epoch and DST transitions, with the fixed clock.

for (const d of ['0', '-1', '86400000', '-62198755200000', '8.64e15', '8.64e15 + 1', 'NaN', '"2024-03-10T02:30:00"', '"2024-11-03T01:30:00-05:00"',
  '"2024-03-31T01:00:00Z"', '"2024-10-27"', '"2024-02-30"', '"2024-13-01"', '"+275760-09-13T00:00:00.000Z"', '"-000001-01-01T00:00:00Z"',
  '"1970-01-01T00:00:00.5Z"', '"2024-03-05T10:00:00.123456Z"', '"2024-03-05 10:00"', '"March 5, 2024"', '2024, 2, 10, 2, 30', '2024, 10, 3, 1, 30',
  '99, 0', '0, 0, 1', '2020, 0, 31', '2024, 1, 29', '2023, 1, 29', '2024, 0, 1, 24', '2024, 11, 31, 23, 59, 59, 999']) {
  for (const m of ['getTime()', 'toISOString()', 'toString()', 'toUTCString()', 'toDateString()', 'getDay()', 'getFullYear()', 'getMonth()',
    'getDate()', 'getHours()', 'getTimezoneOffset()', 'toJSON()', 'valueOf()']) {
    add('dates', `new Date(${d}).${m}`)
  }
}
for (const e of ['Date.now()', 'new Date().toISOString()', 'typeof Date()', 'Date().length', 'Date.UTC(2024, 1, 29)', 'Date.UTC(99)',
  'Date.UTC()', 'Date.parse("2024-03-05")', 'Date.parse("2024-03-05T10:00:00+01:00")', 'Date.parse("garbage")',
  '(() => { const d = new Date(0); d.setMonth(13); return d.toISOString(); })()',
  '(() => { const d = new Date(Date.UTC(2024, 0, 31)); d.setMonth(1); return d.toISOString(); })()',
  '(() => { const d = new Date(NaN); return [d.setDate(1), d.setFullYear(2020)]; })()',
  '(() => { const d = new Date(0); d.setHours(25, 61, 61, 1001); return d.getTime(); })()',
  'new Date(new Date(5)).getTime()', 'new Date(2024, 0) - new Date(2023, 0)', 'new Date(0) + 1', '+new Date(7)',
  'new Date(0) == "Thu Jan 01 1970 00:00:00 GMT+0000 (Coordinated Universal Time)"', 'JSON.stringify({d: new Date(1e12)})']) {
  add('dates', e)
}

// 8. Interpreter features.

const PROGRAMS = [
  // functions and closures
  '(() => { function f(a, b = a + 1, ...r) { return [a, b, r]; } return [f(1), f(1, 2, 3, 4), f.length, f.name]; })()',
  '(() => { const add = (x) => (y) => x + y; return add(2)(3); })()',
  '(() => { let n = 0; const inc = () => ++n; inc(); inc(); return n; })()',
  '(() => { const fs = []; for (let i = 0; i < 3; i++) fs.push(() => i); return fs.map((f) => f()); })()',
  '(() => { const fs = []; for (var i = 0; i < 3; i++) fs.push(() => i); return fs.map((f) => f()); })()',
  '(() => { function fact(n) { return n <= 1 ? 1 : n * fact(n - 1); } return fact(10); })()',
  '(() => { const fib = (n) => n < 2 ? n : fib(n - 1) + fib(n - 2); return fib(15); })()',
  '(() => { return typeof hoisted; function hoisted() {} })()',
  '(() => { try { return x; } catch (e) { return e instanceof ReferenceError; } let x = 1; })()',
  '(() => { const o = { name: "o", m() { return this.name; }, a: () => typeof this }; return [o.m(), o.a()]; })()',
  '(() => { const f = function named() { return typeof named; }; return [f(), f.name]; })()',
  '(() => { const anon = () => 1; const obj = { k: () => 2, ["c" + 1]: function () {} }; return [anon.name, obj.k.name, obj.c1.name]; })()',
  '(() => { function f() { return this; } return [f(), f.call(5), f.apply("s"), f.bind(null)()]; })()',
  '(() => { const b = Math.max.bind(null, 5); return b(1, 9); })()',
  '(() => { "use strict"; const c = 1; try { c = 2; } catch (e) { return e.name; } })()',
  // loops, labels, switch
  '(() => { let s = 0; for (let i = 0; i < 10; i++) { if (i % 2) continue; if (i > 6) break; s += i; } return s; })()',
  '(() => { let s = ""; outer: for (const a of [1, 2, 3]) { for (const b of [1, 2, 3]) { if (b === 2) continue outer; if (a === 3) break outer; s += a + "" + b + ","; } } return s; })()',
  '(() => { let i = 0; do { i++; } while (i < 5); return i; })()',
  '(() => { let i = 0, s = 0; while (true) { if (++i > 4) break; s += i; } return s; })()',
  '(() => { const out = []; for (const k in { b: 1, a: 2, 1: 3, 0: 4 }) out.push(k); return out; })()',
  '(() => { const out = []; for (const k in [5, , 7]) out.push(k); return out; })()',
  '(() => { const f = (x) => { switch (x) { case 1: return "one"; case "1": return "str"; case 2: case 3: return "few"; default: return "many"; } }; return [f(1), f("1"), f(3), f(9)]; })()',
  '(() => { let s = ""; switch (2) { case 1: s += "a"; case 2: s += "b"; case 3: s += "c"; break; case 4: s += "d"; } return s; })()',
  '(() => { let s = ""; switch (5) { default: s += "d"; case 1: s += "1"; } return s; })()',
  'blk: { break blk; }',
  // try/catch/finally
  '(() => { try { throw new TypeError("bad"); } catch (e) { return [e.name, e.message, e instanceof TypeError, e instanceof Error, String(e)]; } })()',
  '(() => { let log = []; try { log.push("t"); return log; } finally { log.push("f"); } })()',
  '(() => { try { return 1; } finally { return 2; } })()',
  '(() => { try { null.x; } catch ({ name }) { return name; } })()',
  '(() => { try { undefined(); } catch (e) { return e.constructor === TypeError; } })()',
  '(() => { try { throw 42; } catch (e) { return e + 1; } })()',
  '(() => { try { [].reduce((a, b) => a); } catch (e) { return e.name; } })()',
  '(() => { try { new Array(-1); } catch (e) { return e.name; } })()',
  '(() => { const e = new Error("m", { cause: 1 }); return [e.cause, e.message, Object.keys(e), e.toString()]; })()',
  '(() => { throw new RangeError("x"); })()',
  '(() => { throw { code: 7 }; })()',
  // destructuring and spread
  '(() => { const { a, b: { c = 5 } = {}, ...rest } = { a: 1, d: 4, e: 5 }; return [a, c, rest]; })()',
  '(() => { const [x, , y = 3, ...z] = [1, 2, undefined, 4, 5]; return [x, y, z]; })()',
  '(() => { let a = 1, b = 2; [a, b] = [b, a]; return [a, b]; })()',
  '(() => { const o = {}; ({ x: o.x, y: o["y"] = 9 } = { x: 1 }); return o; })()',
  '(() => { const [a, b] = "\\ud83d\\ude00z"; return [a, b]; })()',
  '(() => { const m = new Map([["k", 1]]); const [[k, v]] = m; return k + v; })()',
  '(() => { const { length } = "hello"; return length; })()',
  '(() => { const { 0: first, length } = ["a", "b"]; return first + length; })()',
  '(() => { try { const { a } = null; } catch (e) { return e.name; } })()',
  '({ ...[1, 2], ..."hi", ...null })',
  '[..."ab", ...new Set([1, 1, 2]), ...new Map([[1, 2]])]',
  'Math.max(...[1, 5, 3], ...[])',
  '(() => { function f(...args) { return args.length; } return f(...[1, 2], 3); })()',
  // getters, setters, objects
  '(() => { const o = { _v: 1, get v() { return this._v * 2; }, set v(x) { this._v = x; } }; o.v = 5; return [o.v, Object.keys(o)]; })()',
  '(() => { const o = { a: 1 }; Object.defineProperty(o, "b", { value: 2, enumerable: false }); return [o.b, Object.keys(o), JSON.stringify(o)]; })()',
  '(() => { const o = Object.freeze({ a: 1 }); try { o.a = 2; } catch (e) { return [e.name, o.a, Object.isFrozen(o)]; } })()',
  '(() => { const a = Object.freeze([1]); try { a.push(2); } catch (e) { return [e.name, a.length]; } })()',
  '(() => { const o = { b: 1, a: 2, 10: 3, 2: 4, "-1": 5 }; return Object.entries(o); })()',
  '(() => { const o = { a: 1 }; delete o.a; return ["a" in o, Object.keys(o).length]; })()',
  '(() => { const p = { greet() { return "hi " + this.n; } }; const o = Object.create(p); o.n = "x"; return [o.greet(), Object.keys(o), p.isPrototypeOf(o)]; })()',
  '({ __proto__: { inherited: 1 }, own: 2 }).inherited',
  '(() => { const o = { __proto__: null }; return Object.getPrototypeOf(o) === null; })()',
  '(() => { const o = { a: { b: { c: 1 } } }; return [o?.a?.b?.c, o.x?.y.z, o.a?.["b"], o.f?.()]; })()',
  '(() => { const o = { n: 1, inc() { this.n++; return this; } }; return o.inc().inc().n; })()',
  '(() => { const counts = {}; for (const w of "a b a c b a".split(" ")) counts[w] = (counts[w] ?? 0) + 1; return counts; })()',
  '(() => { let a = null; a ??= 5; let b = 0; b ||= 7; let c = 1; c &&= 9; return [a, b, c]; })()',
  '(() => { const o = { x: 1 }; o.x += 2; o.x **= 2; o.x %= 5; o["x"] <<= 1; return o.x; })()',
  '(() => { let i = 0; const a = [i++, i++, ++i, i--]; return [a, i]; })()',
  '1 / [...new Set([-0])][0] === Infinity',
  'Object.is([...new Set().add(-0)][0], 0)',
  'new Set([0]).add(-0)',
  'new Map([[-0, -0]])',
  'new Map().set(-0, -0)',
  '(() => { const s = new Set(); s.add(1).add(2).add(1); const m = new Map(); m.set(NaN, 1).set(0, "z"); return [s.size, m.get(NaN), m.get(-0), [...m.keys()]]; })()',
  '(() => { const m = new Map([[1, "a"], [2, "b"], [3, "c"]]); const out = []; m.forEach((v, k) => { out.push(k + v); if (k === 1) { m.delete(2); m.set(4, "d"); } }); return out; })()',
  '(() => { const s = new Set([3, 1, 2]); const it = s.values(); it.next(); s.delete(1); return [...it]; })()',
  // classes
  '(() => { class A { constructor(x) { this.x = x; } get double() { return this.x * 2; } static make() { return new A(3); } } return [A.make().double, typeof A, A.name]; })()',
  '(() => { class A { f = 1; g = this.f + 1; m() { return this.g; } } class B extends A { constructor() { super(); this.h = 3; } m() { return super.m() * 10; } } const b = new B(); return [b.f, b.g, b.h, b.m(), b instanceof A, Object.keys(b)]; })()',
  '(() => { class C { static count = 0; static { C.count = 5; } } return C.count; })()',
  '(() => { class A {} try { A(); } catch (e) { return e.name; } })()',
  '(() => { class Pt { constructor(x, y) { this.x = x; this.y = y; } toString() { return `(${this.x}, ${this.y})`; } } return `${new Pt(1, 2)}`; })()',
  '(() => { class A { constructor() { return { custom: true }; } } return new A(); })()',
  '(() => { function F(a) { this.a = a; } F.prototype.get = function () { return this.a; }; const f = new F(4); return [f.get(), f instanceof F, Object.keys(f)]; })()',
  '(() => { class A { m() { return "A"; } } class B extends A { m() { return "B" + super.m(); } } return new B().m(); })()',
  '(() => { const C = class {}; const D = class Named {}; return [C.name, D.name]; })()',
  // misc
  '(() => { const a = [3, 1, 2]; const b = a.toSorted(); return [a, b, a.toReversed(), a.with(0, 9)]; })()',
  '(() => { const a = [5, 1, 4]; a.sort((x, y) => y - x); return a; })()',
  '(() => { const a = [5, 1, 4]; a.sort((x, y) => x > y); return a; })()',
  '(() => { const a = [{ n: "b", v: 1 }, { n: "a", v: 1 }, { n: "c", v: 0 }]; return a.sort((x, y) => x.v - y.v).map((x) => x.n); })()',
  '[3, 20, 100, undefined, , 1].sort()',
  '(() => { const a = [1, 2, 3, 4, 5]; const r = a.splice(1, 2, "x", "y", "z"); return [a, r]; })()',
  '(() => { const a = [1, 2]; a.length = 5; a[7] = 8; return [a.length, a, 3 in a]; })()',
  '(() => { const a = []; a[2] = 1; return [a, a.map((x) => x * 2), a.forEach((x) => x), a.indexOf(undefined), a.includes(undefined)]; })()',
  '[1, [2, [3, [4]]]].flat(2)',
  '[[1, 2], [3]].flatMap((x) => x)',
  'Array.from({ length: 3 }, (_, i) => i * 2)',
  'Array.from(new Map([[1, 2]]).entries())',
  'Array.from([1, 2, 3].entries())',
  '[1, 2, 3].reduceRight((a, b) => a + b, "")',
  '(() => { const a = [1, 2, 3]; const out = []; for (const x of a) { out.push(x); if (x === 1) a.push(4); } return out; })()',
  '(() => { const it = [1, 2, 3].values(); return [it.next(), [...it], it.next()]; })()',
  '[1, 2, 3].values().toArray()',
  'Object.groupBy([1, 2, 3, 4], (x) => (x % 2 ? "odd" : "even"))',
  'Object.fromEntries(new Map([["a", 1], ["b", 2]]))',
  'Object.assign({}, "ab", null, { c: 1 })',
  'typeof Object.prototype.toString.call',
  '[Object.prototype.toString.call([]), Object.prototype.toString.call(null), Object.prototype.toString.call(new Map().keys())]',
  '[typeof null, typeof [], typeof (() => 1), typeof Math, typeof JSON.parse, typeof 1n, typeof undeclared]',
  '[1 == "1", null == 0, undefined == null, NaN != NaN, [1] == 1, ({}) == "[object Object]", [2] > 1]',
  '[1 < 2 < 3, 3 > 2 > 1, "b" > "a", "B" > "a", null + undefined]',
  '[0.1 * 3, 9007199254740993, 1e21 + 1, -0 === 0, Object.is(-0, 0), 1 / -0]',
  '[10n ** 20n, 7n / 2n, -7n % 3n, 1n << 70n, -9n >> 1n, 5n & 3n, ~5n, BigInt("0x1f"), BigInt(2 ** 53)]',
  '(() => { try { 1n + 1; } catch (e) { return e.name; } })()',
  '`a${1}b${"c"}d${[1, 2]}e${{}}`',
  '(() => { const t = (s, ...v) => s.raw.join("|") + v.join(); return t`x${1}y`; })()',
  'void 0 ?? "d"',
  '(1, 2, 3)',
  '!!document',
  'Symbol.iterator in []',
  '[].constructor === Array',
  '({}).constructor.name',
  '(() => { let x = 1; { let x = 2; } return x; })()',
  '(() => { var v = 1; { var v = 2; } return v; })()',
  '(() => { const f = () => { return arguments.length; }; return 1; })()',
  '(() => { let s = 0; for (let i = 0; i < 100000; i++) s += i; return s; })()',
  '(() => { while (true) {} })()',
  '(() => { const f = (n) => f(n + 1); return f(0); })()',
  '"x".repeat(2 ** 28).length',
  'new Array(2 ** 32 - 1).length',
  '(() => { const a = []; a.length = 2 ** 32 - 1; return a.length; })()',
]
for (const p of PROGRAMS) add('interpreter', p)

// Extra per-builtin coverage over common component data.
const ARR = '[{ id: 2, n: "b", t: ["x"] }, { id: 1, n: "a", t: [] }, { id: 3, n: "c", t: ["y", "z"] }]'
for (const c of ['map((x) => x.n)', 'filter((x) => x.t.length)', 'find((x) => x.id === 1)', 'findIndex((x) => x.id === 3)',
  'findLast((x) => x.id > 1)', 'findLastIndex((x) => x.id > 5)', 'some((x) => x.n === "c")', 'every((x) => x.id)',
  'reduce((a, x) => a + x.id, 0)', 'map((x, i, arr) => i + "/" + arr.length)', 'flatMap((x) => x.t)', 'slice(1)', 'at(-1).n',
  'map(({ id, n }) => `${id}:${n}`).join(", ")', 'toSorted((a, b) => a.id - b.id).map((x) => x.n)', 'concat([1], 2).length',
  'map((x) => x.t.join("|") || "-")', 'entries().next().value', 'keys().next()', 'indexOf(1)', 'lastIndexOf(undefined)',
  'includes(NaN)', 'join()', 'toString()', 'fill(0, 1, 2)', 'reverse().map((x) => x.id)', 'with(-1, null)', 'toSpliced(0, 1)']) {
  add('builtins', `${ARR}.${c}`)
}
for (const o of ['{ a: 1, b: "x", c: [1] }', '[3, 4]', '"str"', '5', 'null', 'new Map([[1, 2]])', 'Object.create({ p: 1 })']) {
  for (const f of ['keys', 'values', 'entries', 'getOwnPropertyNames', 'isFrozen', 'getPrototypeOf']) add('builtins', `Object.${f}(${o})`)
  add('builtins', `Object.hasOwn(${o}, "a")`)
  add('builtins', `JSON.stringify(${o})`)
}

// 9. Module code: the evaluator sees the whole module but evaluates only the
// final expression, resolving outer declarations on demand. Node runs the
// module, so any mutation the evaluator misses shows up as a mismatch.

const MODULES = [
  ['const f=(()=>{const a=[]; const key="push"; return ()=>a[key](1)})(); f();', 'f()'],
  ['const a=[1]; const o={slice(){return a}}; o.slice().push(2);', 'a.length'],
  ['const f = (() => { let n = 0; return () => ++n; })(); f();', 'f()'],
  ['const o = (() => { let n = 0; return {get x(){return ++n}} })(); o.x;', 'o.x'],
  ['const o = (() => { let n = 0; return {inc(){n += 1}, read(){return n}} })(); const a=o; a.inc();', 'o.read()'],
  ['const o = (() => { let n = 0; return {set x(v){n=v}, get x(){return n}} })(); const a=o; a.x=7;', 'o.x'],
  ['const xs=[1]; const a=xs; const method="push"; a[method](2);', 'xs.length'],
  ['const it=[1,2].values(); it.next();', 'it.next().value'],
  ['const items = [{ id: 1, n: "a" }, { id: 2, n: "b" }];', 'items.map((i) => i.n).join(",")'],
  ['const items = [1, 2]; items.push(3);', 'items.length'],
  ['function fmt(n) { return n.toFixed(2); }', 'fmt(3.14159)'],
  ['const base = 10; const scaled = base * 3;', 'scaled + 1'],
  ['let counter = 1; counter++;', 'counter'],
  ['const a = { x: 1 }; const b = a; b.x = 2;', 'a.x'],
  ['const cfg = { title: "T", links: [{ href: "/", label: "Home" }, { href: "/docs", label: "Docs" }] }; const nav = cfg.links.map((l) => l.label);', 'nav.join(" | ")'],
  ['const { a, b: [c] } = { a: 1, b: [2] };', 'a + c'],
  ['const f = () => late; const late = 5;', 'f()'],
  ['const Math = { max: () => 42 };', 'Math.max(1, 2)'],
  ['class P { constructor(n) { this.n = n; } get label() { return "#" + this.n; } }', 'new P(3).label'],
  ['class Q { static count = 0; } Q.count++;', 'Q.count'],
  ['const rate = 0.2; function tax(x) { return x * rate; }', 'tax(100)'],
  ['let rate = 0.2; function tax(x) { return x * rate; }', 'tax(100)'],
  ['const list = [3, 1, 2]; const sorted = [...list].sort();', 'sorted'],
  ['const list = [3, 1, 2]; list.sort();', 'list'],
  ['const COLORS = Object.freeze({ red: "#f00", blue: "#00f" });', 'Object.keys(COLORS).map((k) => k + "=" + COLORS[k]).join(";")'],
  ['const o = Object.freeze({ a: 1 }); Object.assign(o, { b: 2 });', 'o'],
  ['const merged = Object.assign({}, { a: 1 }, { b: 2 });', 'merged'],
  ['const o = { get v() { return 1; } };', 'o.v'],
  ['const cls = (...xs) => xs.filter(Boolean).join(" ");', 'cls("a", false && "b", "c", null)'],
  ['const published = new Date("2024-03-05T00:00:00Z");', 'published.getUTCFullYear() + "/" + (published.getUTCMonth() + 1)'],
  ['const data = JSON.parse(\'{"a":[1,2]}\');', 'data.a.length'],
  ['const items = ["a", "b"];', 'items.map((x) => <li>{x}</li>)'],
  ['const a = b; const b = 1;', 'a'],
  ['const counter = { n: 0, inc() { this.n++; } }; counter.inc();', 'counter.n'],
  ['const items = [1]; function add(a) { a.push(2); } add(items);', 'items'],
  ['const items = [1]; const f = () => items.push(9);', 'items.length'],
  ['const sizes = { sm: 8, md: 12, lg: 16 }; const pad = (s) => `${sizes[s] ?? 0}px`;', '["sm", "lg", "xl"].map(pad)'],
  ['const posts = [{ t: "b", d: "2024-02-01" }, { t: "a", d: "2024-03-01" }]; const recent = posts.toSorted((x, y) => (x.d < y.d ? 1 : -1));', 'recent.map((p) => p.t)'],
  ['const theme = { dark: { bg: "#000" }, light: { bg: "#fff" } }; function bg(mode = "light") { return theme[mode].bg; }', '[bg(), bg("dark")]'],
  ['const xs = [1, 2, 3]; for (const x of xs) {}', 'xs.length'],
  ['const xs = [1, 2, 3]; const total = xs.reduce((a, b) => a + b, 0);', 'total'],
  ['const m = new Map([["a", 1]]); m.set("b", 2);', 'm.size'],
  ['const s = new Set([1]);', 's.has(1)'],
  ['function outer() { const inner = 2; return inner; }', 'outer()'],
  ['const greeting = "Hello"; const who = greeting.length > 3 ? "world" : "you";', '`${greeting}, ${who}!`'],
  ['const pairs = Object.entries({ a: 1, b: 2 });', 'pairs.map(([k, v]) => k + v).join()'],
  ['const fns = { double: (x) => x * 2 }; fns.double = (x) => x * 3;', 'fns.double(2)'],
  ['const arr = [1, 2]; arr[0] = 5;', 'arr[0]'],
  ['const obj = { list: [1] }; obj.list.push(2);', 'obj.list.length'],
  ['const obj = { n: 1 }; delete obj.n;', 'obj.n'],
  ['const label = (n) => (n === 1 ? "item" : "items");', '[0, 1, 2].map((n) => `${n} ${label(n)}`)'],
]
for (const [prelude, probe] of MODULES) add('module', probe, undefined, prelude)

cases.forEach((c, i) => (c.id = i))
const out = { node: process.version, clock: CLOCK, cases }
const text = JSON.stringify(out)
fs.mkdirSync(path.dirname(outFile), { recursive: true })
fs.writeFileSync(outFile, text + '\n')
const byCat = {}
for (const c of cases) byCat[c.cat] = (byCat[c.cat] ?? 0) + 1
console.log(`wrote ${cases.length} cases (${(text.length / 1e6).toFixed(2)} MB) to ${path.relative(repo, outFile)}`)
console.log('by category:', byCat, 'components extracted:', componentCount)
if (goDisagreements.length) {
  console.log(`Go jsvalue expectations that disagree with Node (${goDisagreements.length}):`)
  for (const d of goDisagreements) console.log(`  ${d.src}\n    go:   ${JSON.stringify(d.go)}\n    node: ${JSON.stringify(d.node)}`)
}
process.exit(0)
