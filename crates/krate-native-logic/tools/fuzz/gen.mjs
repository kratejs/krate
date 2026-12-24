// Random programs of JavaScript, seeded. A program is a header of declarations
// and blocks that each log what they did; `source` puts a choice of them
// together, so that a difference can be narrowed to one block.

export function rng(seed) {
  let s = (seed * 2654435761 + 0x9e3779b9) >>> 0;
  const next = () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const int = (n) => Math.floor(next() * n);
  return {
    int,
    pick: (list) => list[int(list.length)],
    chance: (p) => next() < p,
    some: (list, n) => Array.from({ length: n }, () => list[int(list.length)]),
  };
}

const NUMS = ['0', '1', '2', '3', '5', '7', '-1', '-0', '0.5', '1.5', '100', '2147483647', '-2147483648', '2147483648',
  '4294967295', '4294967296', '9007199254740991', '9007199254740993', '1e21', '-1e-7', '5e-324', 'NaN', 'Infinity', '-Infinity', '0.1', '31', '32', '33'];
const STRS = ["''", "'a'", "'ab'", "'1'", "' 2 '", "'0x10'", "'-0'", "'length'", "'é€'", "'\\ud83d\\ude00x'", "'1e3'", "'b,c,d'"];
const ODD = ['undefined', 'null', 'true', 'false', '[]', '[1]', '({})', "box('b', 3)", '[2, 3]', '10n'];

const BIN = ['+', '-', '*', '/', '%', '**', '&', '|', '^', '<<', '>>', '>>>', '==', '!=', '===', '!==', '<', '>', '<=', '>='];
const NUMBIN = ['+', '-', '*', '/', '%', '**', '&', '|', '^', '<<', '>>', '>>>'];
const ASSIGN = ['=', '+=', '-=', '*=', '/=', '%=', '**=', '&=', '|=', '^=', '<<=', '>>=', '>>>=', '&&=', '||=', '??='];
const NUMASSIGN = ['=', '+=', '-=', '*=', '/=', '%=', '&=', '|=', '^=', '<<=', '>>=', '>>>='];

/// The names a block may use. `n*` only ever hold numbers, `s*` strings.
export function scope() {
  return { n: ['n0', 'n1', 'n2'], a: ['a0', 'a1', 'a2'], s: ['s0', 's1'], arr: ['arr', 'brr'], obj: ['o', 'p'], f: ['f0', 'f1', 'f2'] };
}

function exprs(r, sc) {
  const lit = (kind) => kind === 'num' ? r.pick(NUMS) : kind === 'str' ? r.pick(STRS) : r.chance(0.4) ? r.pick(ODD) : r.chance(0.5) ? r.pick(NUMS) : r.pick(STRS);
  const index = (d) => r.pick([() => r.int(5) + '', () => r.pick(sc.n) + ' & 3', () => '--' + r.pick(sc.n) + ' & 3', () => r.pick(sc.n) + '++ & 3', () => '(' + num(d + 1) + ') & 3']);
  /// Something that can be assigned to.
  const target = (d, numeric) => {
    if (numeric) return r.pick([() => r.pick(sc.n), () => r.pick(sc.n), () => r.pick(sc.n)])();
    return r.pick([
      () => r.pick(sc.a), () => r.pick(sc.a),
      () => r.pick(sc.arr) + '[' + index(d)() + ']',
      () => r.pick(sc.obj) + '.' + r.pick(['x', 'y', 'z']),
      () => r.pick(sc.obj) + '[' + r.pick(["'x'", "T('k', 'y')", "box('k', 1)", r.pick(sc.a)]) + ']',
    ])();
  };
  function num(d = 0) {
    if (d > 3 || r.chance(0.2)) return r.chance(0.5) ? r.pick(sc.n) : r.pick(NUMS).replace(/^-(.*)/, '((-1) * $1)');
    return r.pick([
      () => '(' + num(d + 1) + ' ' + r.pick(NUMBIN) + ' ' + num(d + 1) + ')',
      () => '(' + r.pick(sc.n) + ' ' + r.pick(NUMASSIGN) + ' ' + num(d + 1) + ')',
      () => r.pick(sc.n) + r.pick(['++', '--']),
      () => r.pick(['++', '--']) + r.pick(sc.n),
      () => '(' + r.pick(['-', '~', '+']) + '(' + num(d + 1) + '))',
      () => 'Math.' + r.pick(['abs', 'floor', 'ceil', 'round', 'trunc', 'sign', 'sqrt', 'fround', 'clz32']) + '(' + num(d + 1) + ')',
      () => 'Math.' + r.pick(['max', 'min', 'imul', 'pow']) + '(' + num(d + 1) + ', ' + num(d + 1) + ')',
      () => '(' + bool(d + 1) + ' ? ' + num(d + 1) + ' : ' + num(d + 1) + ')',
      () => '(' + num(d + 1) + ', ' + num(d + 1) + ')',
      () => 'f0(' + num(d + 1) + ', ' + num(d + 1) + ')',
      () => '(' + str(d + 1) + ').length',
      () => '(' + str(d + 1) + ').charCodeAt(' + num(d + 1) + ')',
    ])();
  }
  function str(d = 0) {
    if (d > 3 || r.chance(0.3)) return r.chance(0.5) ? r.pick(sc.s) : r.pick(STRS);
    return r.pick([
      () => '(' + str(d + 1) + ' + ' + any(d + 1) + ')',
      () => '(' + any(d + 1) + ' + ' + str(d + 1) + ')',
      () => '`p${' + any(d + 1) + '}q${' + any(d + 1) + '}`',
      () => '(' + r.pick(sc.s) + ' ' + r.pick(['=', '+=']) + ' ' + any(d + 1) + ')',
      () => 'String(' + any(d + 1) + ')',
      () => '(' + str(d + 1) + ').' + r.pick(['slice', 'substring', 'substr']) + '(' + num(d + 1) + ', ' + num(d + 1) + ')',
      () => '(' + str(d + 1) + ').charAt(' + num(d + 1) + ')',
      () => '(' + num(d + 1) + ').toString(' + r.pick(['', '2', '16', '36', '7']) + ')',
    ])();
  }
  function bool(d = 0) {
    if (d > 3 || r.chance(0.25)) return r.pick(['true', 'false', r.pick(sc.n) + ' > 0', r.pick(sc.a), '!' + r.pick(sc.a)]);
    return r.pick([
      () => num(d + 1) + ' ' + r.pick(['<', '>', '<=', '>=', '===', '!==']) + ' ' + num(d + 1),
      () => any(d + 1) + ' ' + r.pick(['==', '!=', '===', '<', '>=']) + ' ' + any(d + 1),
      () => '!(' + any(d + 1) + ')',
      () => '(' + bool(d + 1) + ' ' + r.pick(['&&', '||']) + ' ' + bool(d + 1) + ')',
      () => "('x' in " + r.pick(sc.obj) + ')',
    ])();
  }
  function any(d = 0) {
    if (d > 3 || r.chance(0.2)) return r.pick([() => r.pick(sc.a), () => r.pick(sc.n), () => r.pick(sc.s), () => lit('any')])();
    return r.pick([
      () => num(d + 1),
      () => str(d + 1),
      () => bool(d + 1),
      () => '(' + any(d + 1) + ' ' + r.pick(BIN.filter((o) => o !== '**')) + ' ' + any(d + 1) + ')',
      () => '(' + target(d, false) + ' ' + r.pick(ASSIGN) + ' ' + any(d + 1) + ')',
      () => '(' + target(d, false) + r.pick(['++', '--']) + ')',
      () => '(' + r.pick(['++', '--']) + target(d, false) + ')',
      () => "T('" + r.int(9) + "', " + any(d + 1) + ')',
      () => r.pick(sc.arr) + '[' + index(d)() + ']',
      () => r.pick(sc.obj) + '.' + r.pick(['x', 'y', 'z']),
      () => r.pick(sc.obj) + '?.' + r.pick(['x', 'y', 'm?.(1)', '[' + any(d + 1) + ']']),
      () => '(' + any(d + 1) + ')?.' + r.pick(['length', 'x', '[' + any(d + 1) + ']', 'valueOf?.().length']),
      () => '(' + any(d + 1) + ' ' + r.pick(['&&', '||', '??']) + ' ' + any(d + 1) + ')',
      () => '(' + bool(d + 1) + ' ? ' + any(d + 1) + ' : ' + any(d + 1) + ')',
      () => '(' + any(d + 1) + ', ' + any(d + 1) + ')',
      () => r.pick(sc.f) + '(' + args(d) + ')',
      () => r.pick(sc.obj) + '.m(' + args(d) + ')',
      () => r.pick(sc.obj) + "['m'](" + args(d) + ')',
      () => '[' + args(d) + ']',
      () => '({ x: ' + any(d + 1) + ', [' + str(d + 1) + ']: ' + any(d + 1) + ', ...' + r.pick(sc.obj) + ' })',
      () => 'typeof ' + r.pick([...sc.a, ...sc.n, 'nothing']),
      () => 'delete ' + r.pick(sc.obj) + '.' + r.pick(['z', 'w']),
      () => '((' + r.pick(sc.a) + ' = ' + any(d + 1) + ') ?? ' + r.pick(sc.a) + ')',
    ])();
  }
  function args(d) {
    return Array.from({ length: r.int(4) }, () => r.chance(0.12) ? '...' + r.pick(['arr', 'brr', 's0', '[' + any(d + 2) + ']']) : any(d + 1)).join(', ');
  }
  return { num, str, bool, any, args, lit, target };
}

const STATE = "LOG('s', n0, n1, n2, a0, a1, a2, s0, s1, arr, brr);";

/// The declarations every program has, at module level or inside `main`.
function header(r, loop) {
  const e = exprs(r, scope());
  const values = [...Array(3)].map(() => e.lit('any'));
  const lets = loop
    ? `let n0 = PN[R % PN.length], n1 = PN[(R * 3 + 1) % PN.length], n2 = R % 7;
let a0 = PA[R % PA.length](), a1 = PA[(R * 5 + 2) % PA.length](), a2 = PA[(R >> 3) % PA.length]();
let s0 = 'r' + (R % 4), s1 = '';
let arr = R % 9 === 8 ? new Int16Array([1, 2, 3]) : [1, R, 3, 4].slice(0, 2 + (R % 3)), brr = [a0, , a1];
let o = R % 5 === 0 ? { y: 1, x: R } : R % 5 === 1 ? { x: R, y: 1 } : R % 5 === 2 ? acc('o', R) : R % 5 === 3 ? { x: R, y: 1, z: 2, m(u) { return u; } } : Object.create({ x: R, m() { return this.x; } });
let p = R % 3 === 0 ? spy('p', { x: 1 }) : acc('p', 2);`
    : `let n0 = ${r.pick(NUMS)}, n1 = ${r.pick(NUMS)}, n2 = ${r.int(9)};
let a0 = ${values[0]}, a1 = ${values[1]}, a2 = ${values[2]};
let s0 = ${r.pick(STRS)}, s1 = '';
let arr = [1, 2, 3, 4], brr = [a0, , a1];
let o = acc('o', ${r.int(5)});
let p = ${r.pick(["spy('p', { x: 1 })", '{ x: 2, y: 3 }', "acc('p', 2)", 'spy(\'p\', [1, 2])'])};`;
  const funcs = `function f0(u, v) { return ${r.pick(['u + v', 'u - v', 'n0 + u', '(n1++, u)', 'v === undefined ? u : v', 'u * 2 + (v | 0)'])}; }
function f1(u = n0++, v = u, ...w) { ${r.pick(['return [u, v, w.length];', "LOG('f1', u, v); return arguments.length;", 'n1 += 1; return u ?? v;', 'try { return u; } finally { n2++; }'])} }
var f2 = ${r.pick(['(u, v) => (a0 = v, u)', 'function (u) { return [this === undefined, u, arguments.length]; }', '(u) => [() => u + n0][0]()', '(...w) => w.length + a1'])};`;
  return lets + '\n' + funcs;
}

const PRE = `const PN = [0, 1, -1, 2, 7, 0.5, -0, 2147483647, -2147483648, 4294967295, 9007199254740991, NaN, Infinity, 1e21, 31];
const PA = [() => 1, () => '2', () => 2.5, () => null, () => undefined, () => box('r', 4), () => [3], () => -0, () => 2147483648, () => NaN, () => true, () => ({ x: 1 }), () => ''];`;

/// Blocks, each one statement list that may use the names of the header.
const KINDS = {
  // Objects of a few shapes, read and written in runs through more than one
  // name: what knows a shape or keeps a value in hand has to notice.
  shapes(r, e) {
    const make = () => r.pick(['{ a: 1, b: 2, c: 3 }', '{ c: 3, b: 2, a: 1 }', '{ a: n2, b: a0 }', 'Object.create({ a: 7, b: 8, c: 9 })', 'acc("k", 3)', 'new K(n2)', '[1, 2, 3]', 'Object.freeze({ a: 1, b: 2 })',
      '{ __proto__: { set a(v) { LOG("proto set a", v); }, get b() { return "pb"; } } }', 'spy("s", { a: 1, b: 2 })', '{ a: 1, get b() { q.a = 50; return 2; }, set c(v) { q = { a: v, b: v }; } }']);
    const obj = () => r.pick(['q', 'w', 'x', 'many[k % many.length]', 'x.next']);
    const key = () => r.pick(['a', 'b', 'c', 'd']);
    const val = () => r.pick(['k', 'n0++', '"s" + k', `${obj()}.${key()}`, `(q = w, k)`, `(w.${key()} = k)`, `(delete q.${key()}, k)`, `(Object.defineProperty(w, "${key()}", { get: () => 'g', configurable: true }), k)`, `(x = make(), k)`, '(n2 += 1)', e.any(), '{ deep: k }', '[k]']);
    const step = () => r.pick([
      () => `${obj()}.${key()} = ${val()};`,
      () => `${obj()}.${key()} = ${val()};`,
      () => `${obj()}.${key()} ${r.pick(ASSIGN)} ${val()};`,
      () => `${obj()}.${key()}${r.pick(['++', '--'])};`,
      () => `got.push(${obj()}.${key()}, ${obj()}.${key()});`,
      () => `got.push(${obj()}.${key()});`,
      () => `{ const { a, b = k, ...rest } = ${obj()}; got.push(a, b, rest); }`,
      () => `${obj().replace('x.next', 'w')} = ${obj()};`,
      () => `delete ${obj()}.${key()};`,
      () => `if (${obj()}.${key()} ${r.pick(['===', '<', '!='])} ${obj()}.${key()}) got.push('same'); else ${obj()}.${key()} = k;`,
      () => `[${obj()}.${key()}, ${obj()}.${key()}] = [${obj()}.${key()}, ${val()}];`,
    ])();
    return `class K { a; #p; static made = 0; constructor(u) { this.a = u; this.#p = u; this.b = u + 1; if (u % 2) this.c = 2; } bump() { this.#p += 1; this.a = this.#p; this.b = this.a + this.#p; return [this.#p, this.a, this.b]; } }
const make = () => (${make()});
let q = make(), w = ${r.pick(['q', 'make()', make()])}, x = ${make()};
const many = [${make()}, ${make()}, q, ${make()}];
x.next = many[0];
const got = [];
for (let k = 0; k < ${3 + r.int(4)}; k++) {
try {
${Array.from({ length: 4 + r.int(9) }, step).join('\n')}
} catch (z) { caught(z); }
}
LOG(q, w, x, many, got.slice(-12), got.length, n0, n2);
try { const k1 = new K(n2), k2 = new K(1); LOG(k1.bump(), k2.bump(), k1.bump(), Object.keys(k1)); } catch (z) { caught(z); }`;
  },
  // What lives on from round to round, while other things are collected.
  keep(r, e) {
    const fresh = () => r.pick(['{ a: R, s: "v" + R }', '[R, "w" + R, { r: R }]', '(() => { let c = R; return () => c++; })()', 'new Map([["m" + R, { R }]])', 'new Set(["s" + R, R + 0.5])', '"t".repeat(1 + (R % 40)) + R', 'box("kept", R)',
      '(function* () { const l = { R }; yield 1; yield l.R; })()', 'Promise.resolve("p" + R)', '/x(\\d)/g', 'new Date(R)', 'JSON.parse(\'{"j":[\' + R + \',"z"]}\')', 'new Float64Array([R, 0.5])', 'class { #h = R; get h() { return this.#h; } }', 'spy("kp", { R })', 'BigInt(R) ** 3n', '{ ["dyn" + R]: R }', '[a0, s0, o]']);
    return `globalThis.kept ??= { list: [], map: new Map(), set: new Set(), weak: new WeakMap(), obj: {} };
const K = kept, key = { id: R };
K.list[(R * ${1 + r.int(5)}) % ${3 + r.int(20)}] = ${fresh()};
K.map.set(${r.pick(['R % 17', '"k" + (R % 13)', 'key', 'R'])}, ${fresh()});
if (R % ${2 + r.int(4)} === 0) K.map.delete(${r.pick(['(R - 4) % 17', '"k" + ((R + 5) % 13)', 'K.map.keys().next().value'])});
K.set.add(${r.pick(['"e" + (R % 11)', 'R % 7', 'key'])}); K.set.delete(${r.pick(['"e" + ((R * 3) % 11)', '(R + 2) % 7', 'K.set.values().next().value'])});
K.weak.set(key, ${fresh()}); K.obj["p" + (R % ${5 + r.int(30)})] = ${fresh()}; delete K.obj["p" + ((R * 7) % 23)];
const look = (v) => typeof v === 'function' ? (v.prototype ? new v().h : v()) : v && v.next ? v.next().value : v && v.then ? (v.then((x) => LOG('then', x)), 'promise') : v;
LOG(look(K.weak.get(key)), look(K.list[R % ${3 + r.int(20)}]), K.map.size, K.set.size);
if (R % ${7 + r.int(20)} === 0) { LOG(K.list.map(look), [...K.map].slice(-6), [...K.set].slice(-6), Object.entries(K.obj).slice(-5).map(([k, v]) => [k, look(v)])); }
if (R % ${40 + r.int(60)} === 39) { K.map.clear(); K.list.length = 0; }
const t = JSON.stringify([K.list[0], K.obj, { a: R, b: 'x' }, { a: 'y', b: R }]); LOG(t.length, JSON.stringify(JSON.parse(t)).length);`;
  },
  expr(r, e) {
    return Array.from({ length: 2 + r.int(5) }, () => r.pick([
      () => `LOG(${e.any()});`,
      () => `LOG(${e.num()}, ${e.str()});`,
      () => `${e.target(0, false)} ${r.pick(ASSIGN)} ${e.any()}; ${STATE}`,
      () => `LOG(${e.any()}, ${e.any()}, ${e.any()});`,
      () => `if (${e.bool()}) { LOG(${e.any()}); } else { LOG(${e.any()}); }`,
    ])()).join('\n') + '\n' + STATE;
  },
  numbers(r, e) {
    const locals = `let i = ${r.pick(NUMS)}, j = ${r.int(20)}, k = 0, v = [5, 6, 7, 8];`;
    const ie = exprs(r, { n: ['i', 'j', 'k'], a: ['i', 'j'], s: ['s0'], arr: ['v'], obj: ['o'], f: ['f0'] });
    return locals + `\nfor (let c = 0; c < ${1 + r.int(5)}; c++) {\n` + Array.from({ length: 2 + r.int(4) }, () => r.pick([
      () => `${r.pick(['i', 'j', 'k'])} ${r.pick(NUMASSIGN)} ${ie.num()};`,
      () => `v[${r.pick(['--k & 3', 'k++ & 3', 'j & 3', '(i = i + 1) & 3', 'c'])}] ${r.pick(NUMASSIGN)} v[${r.pick(['k & 3', 'j++ & 3', '--i & 3', 'c'])}] ${r.pick(NUMBIN)} ${ie.num()};`,
      () => `k = ${ie.num()} ${r.pick(NUMBIN)} ${ie.num()};`,
      () => `if (${ie.num()} ${r.pick(['<', '>', '===', '>='])} ${ie.num()}) k++; else --j;`,
      () => `LOG(${ie.num()}, i, j, k);`,
      () => `v[v.length] = ${ie.num()};`,
    ])()).join('\n') + `\n}\nLOG(i, j, k, v);`;
  },
  pattern(r, e) {
    return r.pick([
      () => `[${e.target(0)}, ${e.target(0)} = ${e.any()}] = [${e.any()}, ${e.any()}];`,
      () => `[n0, n1] = [n1, n0 + ${e.num()}]; [a0, ...a1] = [${e.any()}, ${e.any()}, ${e.any()}];`,
      () => `({ x: ${e.target(0)} = ${e.any()}, y: ${e.target(0)} = ${e.any()}, ...a2 } = ${r.pick(['o', 'p', '{ x: a0, q: 1 }', "spy('d', { y: 2, w: 3 })"])});`,
      () => `const { [T('key', 'x')]: c = ${e.any()}, y: { length: d = n0++ } = ${e.str()} } = ${r.pick(['o', 'p'])}; LOG(c, d);`,
      () => `const it = { [Symbol.iterator]() { let c = 0; return { next() { LOG('next', c); return { done: c > ${r.int(4)}, value: c++ }; }, return() { LOG('return'); return {}; } }; } }; [a0, , a1 = n0++] = it; LOG(a0, a1);`,
      () => `const f = ({ x = n0++, y = x } = {}, [u, v = u] = [y], w = () => x + v) => { x = 9; return [x, y, u, v, w()]; }; LOG(f(), f(${r.pick(['o', '{ y: 1 }', '{}'])}, ${r.pick(['[1]', "'ab'", '[a0, a1]'])}));`,
      () => `for (const [k, v = ${e.any()}] of Object.entries(${r.pick(['o', 'p', '[a0, a1]', 's0'])})) LOG(k, v);`,
      () => `arr[n2++ & 3] = [brr[0], brr[--n2 & 3]] = [n2, ${e.any()}]; LOG(n2);`,
    ])() + '\n' + STATE;
  },
  closures(r, e) {
    const n = 2 + r.int(3);
    return r.pick([
      () => `const fs = []; for (let i = 0; i < ${n}; i++) { fs.push(() => i); ${r.pick(['', 'i++;', 'fs.push(() => i += 10);', 'if (i) continue;', 'try { if (i === 1) continue; } finally { fs.push(() => -i); }'])} } LOG(fs.map((f) => f()), fs.map((f) => f()));`,
      () => `const fs = []; for (var i = 0, j = ${r.int(4)}; i < ${n}; i++, j++) { const k = j * 2; fs.push(() => [i, j, k]); } LOG(fs.map((f) => f()));`,
      () => `const fs = []; for (let i = 0, g = () => i; i < ${n}; ${r.pick(['i++', '++i', 'i += 1', 'fs.push(g), i++'])}) { fs.push(g, () => i); i ${r.pick(['+= 0', '-= 0', '*= 1'])}; } LOG(fs.map((f) => f()));`,
      () => `const fs = []; for (const k of [1, 2, 3]) { let z = k; fs.push(() => z++); z += 10; } LOG(fs.map((f) => f()), fs.map((f) => f()));`,
      () => `const fs = []; for (const k in { a: 1, b: 2 }) fs.push(() => k); let w = 0; while (w < 3) { const c = w++; fs.push(() => c + w); } LOG(fs.map((f) => f()));`,
      () => `let c = ${r.int(9)}; const inc = () => ++c, get = () => c; const before = c; c = inc() + c++ + get(); LOG(before, c, get());`,
      () => `let c = 1; const bump = () => { c += 10; return c; }; LOG(c + bump(), bump() + c, c += bump(), [c, bump(), c]); let d = 2; d += (() => (d = 100))(); LOG(d);`,
      () => `const make = (u) => { let v = u; return { get: () => v, set: (w) => { v = w; }, twice() { return (v += v); } }; }; const m = make(${e.any()}), q = make(n0); q.set(${e.any()}); LOG(m.get(), m.twice(), q.get(), q.twice());`,
      () => `try { LOG(later); } catch (x) { caught(x); } try { get(); } catch (x) { caught(x); } let later = ${e.any()}; function get() { return later; } LOG(later, get());`,
      () => `const g = () => z; try { g(); } catch (x) { caught(x); } try { z = 1; } catch (x) { caught(x); } const z = 2; try { z += ${e.num()}; } catch (x) { caught(x); } LOG(g(), z);`,
      () => `let h = function self(n) { return n > 0 ? self(n - 1) + n : h === self; }; const old = h; h = null; LOG(old(${r.int(5)}));`,
    ])();
  },
  flow(r, e) {
    const act = () => r.pick(['continue;', 'break;', "return 'r' + i;", "throw new RangeError('x');", 'continue out;', 'break out;', '', 'n0++;', `LOG(${e.any()});`]);
    return `const run = () => {
let got = [];
out: for (let i = 0; i < 3; i++) {
  ${r.pick(['for (let j of [1, 2])', 'for (let j = 0; j < 2; j++)', 'for (let j in { a: 1, b: 2 })'])} {
    try {
      got.push(i + ':' + j);
      if (i === ${r.int(3)}) { ${act()} }
      try { if (${e.bool()}) { ${act()} } } finally { got.push('in'); if (i === ${r.int(3)}) { ${act()} } }
    } catch (x) {
      got.push(x instanceof Error ? x.constructor.name : 'thrown');
      if (i === ${r.int(3)}) { ${act()} }
    } finally {
      got.push('f' + i);
      if (i === ${r.int(4)} && j) { ${act()} }
    }
    LOG(got.length, i, j);
  }
}
LOG(got);
return got.length;
};
LOG(run());
const q = () => { let v = ${r.int(5)}; try { return v++; } finally { v += 10; ${r.pick(['', 'return v;', "LOG('v', v);"])} } };
LOG(q());`;
  },
  switch(r, e) {
    const cases = ['0', '1', "'1'", 'NaN', '-0', 'n2', "T('c', 2)", 'n2++', "'a'", 'undefined', 'null', 'true', 'a0', '--n2', '2147483648'];
    const body = () => r.pick([`got.push(1);`, `got.push(2); break;`, `got.push(a1); ${r.pick(['continue;', 'break out;', ''])}`, `{ let z = ${e.any()}; got.push(z); } break;`, `n2 += 1;`, ``]);
    const list = Array.from({ length: 2 + r.int(4) }, () => `case ${r.pick(cases)}: ${body()}`);
    list.splice(r.int(list.length + 1), 0, `default: got.push('d'); ${r.pick(['break;', ''])}`);
    return `const got = [];\nout: for (const v of [0, 1, '1', 2, NaN, 'a', ${e.any()}]) {\nswitch (${r.pick(['v', 'v', 'T("v", v)'])}) {\n${list.join('\n')}\n}\n}\nLOG(got, n2);`;
  },
  generators(r, e) {
    return r.pick([
      () => `function* g(u) { let x = ${e.any()}; try { const y = (yield x) + ${r.pick(['(yield u)', 'n0++', 'x', '(x = 5)'])}; LOG('y', y, x); x = [yield y, yield* [n1, ${e.any()}], x++]; yield x; return yield* h(); } finally { LOG('fin'); ${r.pick(['', 'yield 99;', 'n2++;'])} } }
function* h() { try { const q = yield 'h'; LOG('q', q); return 'done'; } catch (x) { caught(x); yield 'c'; } finally { LOG('h fin'); } }
const it = g(${e.any()}); let step = it.next('first'); let c = 0;
while (!step.done && c++ < 12) { LOG(step.value); step = c === ${r.int(9)} ? it.${r.pick(['return', 'throw'])}(${r.pick(['7', 'new TypeError()'])}) : it.next(${r.pick(['c', "'n' + c", 'undefined', 'a0'])}); }
LOG(step.value, step.done, it.next().done);`,
      () => `function* g(a, b = n0++) { LOG('start', a, b); for (let i = 0; i < 3; i++) { const got = yield () => i; if (got) i += 1; } return [a, b, n0]; }
const it = g(n0, ...[]); n0 += 5; const [f, k] = it; LOG(f(), k(), it.next()); const all = [...g(${e.any()})]; LOG(all.map((x) => x()));`,
      () => `function* inner() { try { yield 1; yield 2; yield 3; } finally { LOG('closed'); } }
for (const v of inner()) { LOG(v); if (v === ${1 + r.int(3)}) break; }
const [first] = inner(); LOG(first);
const run = () => { for (const v of inner()) { try { if (v > 1) return v; } finally { LOG('after', v); } } }; LOG(run());
try { for (const v of inner()) if (v === 2) null.x; } catch (x) { caught(x); }
LOG(Math.max(...inner()), Array.from(inner(), (v) => v + n0), new Set(inner()).size);`,
      () => `const o2 = { k: 2, *[Symbol.iterator]() { yield this.k++; yield this.k; }, *m(u) { yield [this.k, u, arguments.length]; yield yield u; } };
LOG([...o2, ...o2]); const it = o2.m(${e.any()}, 1); LOG(it.next(), it.next('a'), it.next('b'), it.next('c'));`,
    ])();
  },
  async(r, e) {
    const aw = () => r.pick(['await 1', `await T('aw', ${e.any()})`, 'await null', 'await new Promise((ok) => ok(n0++))', 'await { then(ok) { LOG("then"); ok(n1++); } }', 'await Promise.resolve(a0)']);
    return `const step = async (tag, k) => { let v = k; try { v = v + ${aw()} + v++; LOG(tag, v); ${r.pick(['', `if (k) throw new TypeError();`, 'return await Promise.reject(new RangeError());'])} v += [${aw()}, v, ${aw()}].length; return [v, ${aw()}, v = 1, v]; } catch (x) { caught(x); v += ${aw()}; return v; } finally { LOG('fin', tag, v); } };
const all = [step('one', 1), step('two', ${r.int(3)}), (async () => { for (let i = 0; i < 3; i++) { LOG('tick', i, ${aw()}); } return n0; })()];
Promise.${r.pick(['all', 'allSettled', 'race', 'any'])}(all).then((v) => LOG('all', v), (x) => caught(x)).finally(() => LOG('finally'));
LOG('sync');
${r.pick(['', `(async () => { async function* gen() { try { yield 1; yield Promise.resolve(2); yield* [3, ${aw()}]; } finally { LOG('gen fin'); } } for await (const v of gen()) { LOG('for await', v); if (v === ${1 + r.int(4)}) break; } LOG('left'); })();`,
    `(async () => { const fs = []; for (let i = 0; i < 3; i++) { fs.push(() => i); await i; i += ${r.int(2)}; } LOG(fs.map((f) => f())); })();`,
    `queueMicrotask(() => LOG('micro', n0)); Promise.resolve().then(() => LOG('then 1')).then(() => LOG('then 2')).then(() => LOG('then 3'));`])}`;
  },
  classes(r, e) {
    return r.pick([
      () => `class B { static made = 0; #id = ++B.made; kind = T('field', 'b'); [T('name', 'k')] = this.#id; #list = []; static #secret = ${r.int(9)};
  constructor(u) { LOG('B', u, this.#id, new.target.name); this.u = u; ${r.pick(['', 'return;', 'this.hello();', 'if (u === 1) return { other: 1 };'])} }
  hello() { LOG('hello B', this.kind); return this.#id; }
  get v() { LOG('get v'); return this.#list.length; } set v(x) { LOG('set v', x); this.#list.push(x); }
  static peek(o) { return #id in o ? o.#id + B.#secret : 'no'; }
  #bump(k = 1) { return this.#id += k; }
  bump() { return [this.#bump(), this.#bump(${e.num()}), this.#id++, ++this.#id, this.#id ${r.pick(['+=', '*=', '??=', '||=', '&&='])} ${e.any()}, this.#id]; }
}
class C extends B { extra = (LOG('extra', this.u), this.v); #own = 1;
  constructor(u) { LOG('C before'); ${r.pick(['super(u);', 'super(T("arg", u));', 'const k = () => super(u); k();'])} LOG('C after', this.#own); }
  hello() { return [super.hello(), super.v, (super.v = ${e.any()}), this.v++, super.hello?.()]; }
  set w(x) { super.u = x; super.u += 1; super[T('k', 'z')] ??= x; }
  static make() { return super.peek(new this(1)); }
}
try { const c = new C(${e.any()}); c.v = 1; c.v += 2; LOG(c.hello(), c.bump(), B.peek(c), B.peek({}), C.peek(c)); c.w = ${e.any()}; LOG(c.u, c.z, Object.keys(c)); LOG(C.make()); } catch (x) { caught(x); }`,
      () => `const Base = class { constructor() { this.order = []; this.init?.(); } };
class D extends Base { x = 1; #y = 2; init() { LOG('init', this.x, #y in this); try { this.#y; } catch (x) { caught(x); } } get #z() { return this.#y * 10; } set #z(v) { this.#y = v; } m() { this.#z += 1; this.#z++; [this.#z, this.x] = [this.x + this.#z, this.#z]; return [this.#z, this.x, this?.#y]; } }
LOG(new D().m()); try { D.prototype.m.call({}); } catch (x) { caught(x); } try { D(); } catch (x) { caught(x); }`,
      () => `let count = 0; class E { static a = ++count; static b = this.a + 1; static { this.c = this.b * 2; count += this.c; } static fs = [() => this.a, () => count]; f = () => [this.g, count++]; g = count; toString() { return 'E' + this.g; } valueOf() { return this.g; } }
const x = new E(), y = new E(); LOG(E.a, E.b, E.c, E.fs.map((f) => f()), x.f(), y.f(), x + y, \`\${x}\`, x < y, x == 'E' + x.g);`,
      () => `const proto = { hi() { return 'proto ' + this.k; }, get g() { return this.k * 2; } };
const obj = { __proto__: proto, k: ${e.num()}, hi() { return 'own ' + super.hi() + super.g; }, get h() { return super.g; } }; LOG(obj.hi(), obj.h, obj.g, Object.keys(obj)); delete obj.hi; LOG(obj.hi()); proto.hi = () => 'changed'; LOG(obj.hi());`,
    ])();
  },
  arrays(r, e) {
    const make = r.pick(['[3, 1, , 2, undefined, 10]', '[1, 2, 3]', "['b', 'a', 'c', 'aa']", 'Array(4)', '[, ,]', '[0, -0, NaN, null]', 'Array.from({ length: 5 }, (_, i) => i * n2)', '[n1, n0, s0]']);
    const op = () => r.pick([
      () => `v.some((x) => typeof x === 'object') ? 0 : v.sort(${r.pick(['', '(x, y) => x - y', '(x, y) => (String(x) < String(y) ? -1 : 1)', '(x, y) => (v.length === 4 && v.push(0), y - x)'])})`,
      () => `v.splice(${r.int(5) - 2}, ${r.int(3)}${r.pick(['', ', 8, 9', ', n0'])})`,
      () => `v.slice(${r.int(7) - 3}, ${r.pick(['', '-1', '99', 'n2'])})`,
      () => `v.indexOf(${r.pick(['NaN', 'undefined', '0', '-0', "'a'", '2'])}) + ':' + v.includes(${r.pick(['NaN', 'undefined', '0'])}) + v.lastIndexOf(${r.int(3)})`,
      () => `v.${r.pick(['map', 'filter', 'some', 'every', 'findIndex', 'findLast', 'flatMap'])}((x, i) => (i === 1 && v.${r.pick(['push(7)', 'pop()', 'shift()', 'unshift(6)', 'reverse()', 'at(0)'])}, ${r.pick(['x', 'x > 1', '[x, i]', '!x'])}))`,
      () => `v.${r.pick(['reduce', 'reduceRight'])}((acc, x, i) => acc + ',' + i + x${r.pick(['', ", 's'"])})`,
      () => `(v.length = ${r.int(8)}, v.length)`,
      () => `v.${r.pick(['push', 'unshift'])}(${e.any()}, n0++)`,
      () => `v.${r.pick(['pop', 'shift', 'reverse'])}()`,
      () => `v.fill(n2, ${r.int(4) - 2}, ${r.int(6)})`,
      () => `v.copyWithin(${r.int(4) - 1}, ${r.int(4) - 1})`,
      () => `v.join(${r.pick(['', "'|'", 'undefined'])})`,
      () => `v.concat(${r.pick(['[1], 2', 'v', "'x', [[3]]"])}).flat()`,
      () => `v[${r.pick(['10', '-1', "'x'", '2.5', '"3"', '-0', 'n2', 'v.length'])}] = ${e.any()}`,
      () => `v.at(${r.int(9) - 4})`,
      () => r.chance(0.5) ? 'v.toReversed()' : `v.some((x) => typeof x === 'object') ? 0 : v.toSorted()`,
      () => `v[${r.pick(['v.length - 1', '0', 'n2 & 3'])}] ${r.pick(ASSIGN)} v[v.length ${r.pick(['- 1', '>> 1', ''])}]`,
      () => `delete v[${r.int(4)}]`,
    ])();
    return `const v = ${make};\n` + Array.from({ length: 2 + r.int(5) }, () => `try { LOG(${op()}, v); } catch (x) { caught(x); }`).join('\n') +
      `\nlet c = 0; for (const x of v) { LOG('of', x); if (c++ < 3) v.${r.pick(['push(c)', 'pop()', 'shift()', 'splice(1, 1)', 'unshift(c)'])}; if (c > 9) break; }\nv.forEach((x, i) => { if (i < 2) v.push(i); });\nLOG(v, v.length, Object.keys(v).join());`;
  },
  collections(r, e) {
    return `const m = new Map([[1, 'a'], ['1', 'b'], [NaN, 'c'], [-0, 'd']]), s = new Set([1, 2, 3, o]), w = new WeakMap([[o, 1]]);
let c = 0;
for (const x of s) { LOG(x); if (c++ < 5) { ${r.pick(['s.delete(x); s.add(x)', 's.delete(1); s.add(c + 10)', 's.add(c); s.delete(2)', 's.clear(); s.add(c)', 'if (c === 2) { s.delete(1); s.delete(2); s.add(1); }'])}; } if (c > 12) break; }
c = 0;
m.forEach((v, k) => { LOG(k, v); if (c++ < 4) { ${r.pick(['m.delete(k); m.set(k, v + 1)', 'm.set(c * 100, v)', 'm.delete(1); m.set(1, c)', 'if (c === 1) m.clear(); m.set(c, c)'])}; } });
const it = m.keys(); LOG(it.next().value, m.delete(${r.pick(['1', "'1'", 'NaN', '0'])}), m.set(${e.any()}, ${e.any()}).size, [...it]);
LOG(m.get(0), m.get(-0), m.has(NaN), m.get(n0), s.has(o), w.get(o), w.has(p), m, s);
for (let i = 0; i < 40; i++) m.set('k' + i, i); for (let i = 0; i < 40; i += 2) m.delete('k' + i); LOG(m.size, [...m.values()].slice(-5));`;
  },
  strings(r, e) {
    const str = r.pick(["'hello world'", "'a1b22c333'", "'\\ud83d\\ude00\\u00e9x\\udc00'", "'  pad  '", "'aaa'", "''", 's0 + s1 + n0', "'ß İ ǅ Σ ΣΣ'", "'e\\u0301\\ufb01'"]);
    const re = r.pick(['/a/', '/a/g', '/(\\d)(\\d*)/g', '/(?<L>[a-z])(?<D>\\d)?/g', '/o|l+/gi', '/\\s*/', '/./gu', '/./g', '/$/g', '/(?:)/g', '/b*/y', '/l/gy', '/[^a-z]+/', '/\\b\\w/g', '/(a)|(b)/g']);
    const rep = r.pick(["'-'", "'$&$&'", "'$1.$2'", "'$<D>$<L>'", "'$$ $` $\\' $0 $3'", "(...g) => (LOG('rep', g.slice(0, -1)), g[0].toUpperCase())", "(m) => m.length"]);
    const op = () => r.pick([
      () => `t.replace(re, ${rep})`, () => `t.replaceAll(${r.pick(["'a'", "''", "'l'"])}, ${rep})`, () => `t.split(${r.pick(['re', "''", "' '", "'a'", 're, 2', ''])})`,
      () => `t.match(re)`, () => `[...t.matchAll(new RegExp(re.source, 'g'))].map((x) => [x[0], x.index, x.groups])`, () => `re.exec(t)`, () => `re.test(t) + ':' + re.lastIndex`, () => `t.search(re)`,
      () => `t.${r.pick(['charCodeAt', 'codePointAt', 'at', 'charAt', 'normalize'])}(${r.pick(['', '0', '1', '-1', '99', 'n2'])})`,
      () => `t.${r.pick(['slice', 'substring', 'substr'])}(${r.int(9) - 4}, ${r.pick(['', '-1', '3', 'NaN', 'undefined'])})`,
      () => `t.${r.pick(['indexOf', 'lastIndexOf', 'includes', 'startsWith', 'endsWith'])}(${r.pick(["'l'", "''", "'a'", 'undefined'])}, ${r.pick(['', '1', '-1', '99'])})`,
      () => `t.${r.pick(['padStart', 'padEnd'])}(${r.int(16)}, ${r.pick(["'ab'", "''", 'undefined', 'n2'])})`,
      () => `t.${r.pick(['toUpperCase', 'toLowerCase', 'trim', 'trimStart', 'trimEnd'])}()`,
      () => `[...t].reverse().join('') + t.length + t[0] + t[t.length - 1] + t['1']`,
      () => `t.repeat(${r.int(3)}) + t.concat(1, null)`,
      () => `encodeURIComponent(t.toWellFormed()) + t.isWellFormed()`,
      () => `(t += ${e.any()}, t)`,
    ])();
    return `let t = '' + ${str}; const re = ${re};\n` + Array.from({ length: 3 + r.int(5) }, () => `try { LOG(${op()}); } catch (x) { caught(x); }`).join('\n') +
      `\nlet grown = ''; for (let i = 0; i < 30; i++) { grown += t.charAt(i % (t.length || 1)) || i; if (i % 7 === 0) LOG(grown.length, grown.charCodeAt(i >> 1), grown.slice(-3)); } LOG(grown, grown.indexOf('1'));`;
  },
  convert(r, e) {
    const vals = () => r.pick([...NUMS, ...STRS, "'123.456e2'", "' \\n12px'", "'0b11'", "'Infinity'", "'+.5'", "'5.'", '[[1]]', 'new Date(0).getTime()', 'null', 'undefined', "'9007199254740993'", "'1_000'", 'a0', 'n0', 'n1']);
    const op = () => r.pick([
      () => `Number(v)`, () => `parseInt(v, ${r.pick(['', '10', '16', '2', '36', '0', '37'])})`, () => `parseFloat(v)`, () => `v | 0`, () => `v >>> 0`, () => `v << ${r.int(40)}`, () => `+v`, () => `-v`, () => `~v`,
      () => `String(v)`, () => `\`\${v}\``, () => `v + ''`, () => `v * 1`, () => `JSON.stringify(v)`, () => `Number.isInteger(v)`, () => `Number.isSafeInteger(v)`,
      () => `(+v).toFixed(${r.int(8)})`, () => `(+v).toPrecision(${1 + r.int(20)})`, () => `(+v).toString(${r.pick(['2', '16', '36', '3'])})`, () => `(+v).toExponential(${r.pick(['', '0', '5'])})`,
      () => `v > ${r.pick(NUMS)}`, () => `v == ${r.pick([...NUMS, ...STRS, 'null', 'true'])}`, () => `typeof v + !v`, () => `Math.round(v)`, () => `v % ${r.pick(NUMS)}`, () => `v / ${r.pick(['0', '-0', '3', '-1'])}`, () => `Object.is(v, ${r.pick(['-0', 'NaN', '0'])})`,
      () => `BigInt.asIntN(32, BigInt(Math.trunc(+v) || 0)) * ${r.pick(['3n', '-1n', '18446744073709551616n'])}`,
    ])();
    return `for (const v of [${vals()}, ${vals()}, ${vals()}, ${vals()}]) {\n` + Array.from({ length: 3 + r.int(6) }, () => `try { LOG(${op()}); } catch (x) { caught(x); }`).join('\n') + `\n}`;
  },
  typed(r, e) {
    const T1 = r.pick(['Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array', 'Uint16Array', 'Int32Array', 'Uint32Array', 'Float32Array', 'Float64Array']);
    const T2 = r.pick(['Int8Array', 'Uint8Array', 'Uint16Array', 'Int32Array', 'Uint32Array', 'Float64Array']);
    const val = () => r.pick([...NUMS, 'i * 1000003', '-i * 77.7', "'3'", 'null', 'n0', 'undefined']);
    return `const t = new ${T1}(8), u = new ${T2}(t.buffer${r.pick(['', ', 0, 1', ', 0'])});
for (let i = 0; i < 9; i++) t[i] = ${val()};
LOG(t, u, t.length, t[8], t[-1]);
let k = 0; t[k++] = t[k] ${r.pick(NUMBIN)} ${val().replace('i', 'k')}; t[--k & 7] ${r.pick(NUMASSIGN)} ${val().replace('i', 'k')}; t[k]++; ++t[k + 1]; LOG(t, k);
LOG(t.subarray(${r.int(5) - 2}, ${r.int(9)}), t.slice(-3), t.indexOf(t[2]), t.join(), Array.from(t.map((x) => x * 300)), [...t.entries()].length);
try { t.set(${r.pick(['[1, 2, 3], 2', 'u', 't.subarray(1), 0', '[n0, n1], 7', 't.subarray(0, 4), 2'])}); } catch (x) { caught(x); }
t.sort(); LOG(t, t.reverse(), t.fill(${val().replace('i', '3')}, 6), t.reduce((a, b) => a + b, 0));
const d = new DataView(new ArrayBuffer(12)); d.setInt32(0, ${r.pick(NUMS)}); d.setFloat32(4, ${r.pick(NUMS)}, ${r.pick(['true', 'false'])}); d.setUint16(8, n2 * 40000, true);
LOG(d.getUint32(0), d.getInt16(2, true), d.getFloat32(4), d.getUint8(8), d.getBigUint64?.(0));`;
  },
  json(r, e) {
    return `const v = { a: n0, b: [a0, , undefined, () => 1], c: { d: s0, toJSON(k) { LOG('toJSON', k); return [k, this.d]; } }, ['10']: 1, '2': 2, e: new Date(${r.pick(['0', 'n2 * 1e8', 'NaN', '-1e12'])}), f: o, g: -0, h: NaN, i: '\\u2028' };
const text = JSON.stringify(v, ${r.pick(['null', "['a', 'b', 'd', 10]", '(k, x) => (LOG("key", k), typeof x === "number" ? x + 1 : x)', 'undefined'])}, ${r.pick(['', '2', "'\\t'", '20', '-1', "''"])});
LOG(text);
try { LOG(JSON.parse(text, ${r.pick(['undefined'])})); } catch (x) { caught(x); }
for (const bad of ['{', '1e999', '"\\\\u00e9"', '{"__proto__":1,"a":{"a":1},"a":2}', "'x'", '[1,]', ' -0 ']) { try { LOG(JSON.parse(bad)); } catch (x) { caught(x); } }
const cyc = { list: [] }; cyc.list.push(cyc); try { JSON.stringify(cyc); } catch (x) { caught(x); }`;
  },
  date(r, e) {
    const at = () => r.pick(['0', '-1', '1e12', '8.64e15', '8.64e15 + 1', 'NaN', 'n0', '1700000000000 + n2 * 1234567', '-62198755200000', '253402300800000']);
    return `const d = new Date(${at()});
LOG(d.getTime(), d.getFullYear(), d.getMonth(), d.getDate(), d.getDay(), d.getHours(), d.getTimezoneOffset());
try { LOG(d.toISOString()); } catch (x) { caught(x); }
LOG(d.toJSON(), d.toUTCString(), d.toDateString(), +d - 1);
d.setUTC${r.pick(['Month', 'Date', 'Hours', 'FullYear', 'Minutes', 'Milliseconds'])}(${r.pick(['13', '-1', '0', '99', 'n2', 'NaN'])}); LOG(d.valueOf(), d);
for (const s of ['2020-02-29T12:00:00Z', '2021-02-29', '2020-01-01T00:00', 'Tue, 15 Nov 1994 12:45:26 GMT', '2020-13-01', '+010000-01-01T00:00:00.000Z', 'nothing', '2024-07-01T10:20:30.456+02:30', '2024']) LOG(Date.parse(s));
LOG(new Date(${r.pick(['2024, 0, 31', '99, 11', '2024, 1, 29, 25, 61', '-1, 0'])}).getTime(), Date.UTC(${r.pick(['2000', '2000, 14, -3', '0, 0'])}), new Date(d).getTime());`;
  },
  objects(r, e) {
    return `const q = { b: 1, 2: 'two', a: 2, 1: 'one', [Symbol('s')]: 3, get g() { LOG('g'); return this.a++; }, set g(v) { LOG('set g', v); this.b = v; } };
LOG(Object.keys(q), Object.entries(q), JSON.stringify(q));
const c = { ...q, extra: n0 }; LOG(c, Object.assign({}, q, ${r.pick(['o', 'p', 's0', '[a0, a1]', 'null'])}));
q.g ${r.pick(ASSIGN)} ${e.any()}; q.g++; LOG(q.a, q.b);
Object.defineProperty(q, 'hidden', { value: ${e.any()}, enumerable: ${r.pick(['true', 'false'])}, writable: ${r.pick(['true', 'false'])}, configurable: ${r.pick(['true', 'false'])} });
try { q.hidden ${r.pick(['=', '+=', '||='])} 5; } catch (x) { caught(x); } try { delete q.hidden; } catch (x) { caught(x); }
LOG(q.hidden, Object.getOwnPropertyNames(q), Object.getOwnPropertyDescriptor(q, 'hidden'));
const fz = Object.${r.pick(['freeze', 'seal', 'preventExtensions'])}({ k: 1, arr: [1] });
for (const act of [() => { fz.k = 2; }, () => { fz.n = 1; }, () => delete fz.k, () => fz.k++, () => fz.arr.push(2), () => { fz.k ??= 3; }]) { try { act(); } catch (x) { caught(x); } }
LOG(fz, Object.isFrozen(fz));
const chain = Object.create(q); chain.z = 1; chain.a = 100; for (const k in chain) LOG('in', k);
const grow = {}; for (let i = 0; i < 40; i++) { grow['k' + (i % 25)] = i; if (i % 3 === 0) delete grow['k' + (i >> 1)]; } LOG(Object.keys(grow).join(), Object.values(grow).join());
const px = spy('z', { a: 1 }); px.a ${r.pick(ASSIGN)} ${e.any()}; px.b ||= 2; px.b++; LOG('a' in px, delete px.a, { ...px }, Object.keys(px));
try { null[T('k', 'a')] = T('v', 1); } catch (x) { caught(x); }
try { undefined.f(T('arg', 1)); } catch (x) { caught(x); }
try { q.nothing(T('arg', 2)); } catch (x) { caught(x); }`;
  },
  // Functions that are written at an array method, on what is an array and what only looks like one.
  callbacks(r, e) {
    const lists = ['[3, 1, 2]', '[3, 1, , 2, undefined]', '[]', '[a0, n0, s0]', 'class1.from([1, 2, 3])', 'new Int16Array([5, 6])', "{ length: 1, map: (f) => ['own', f(1, 2)], filter: (f, ...more) => [f(5), more], forEach(f) { return f.call(this, 4); }, reduce: (f, x) => f(x, 1) }", 'null', "'text'", 'Object.assign([1, 2], { map: (f) => f(9) })', '[[1, 2], [3]]', 'arr', 'brr'];
    const act = () => r.pick(['', '', '', 'if (l.length < 9) l.push(n2);', 'l.pop();', 'l.length = 1;', 'n0++;', 'k += i;', "if (i === 1) throw 'at ' + x;", 'l[i] = x + 1;', 'l = [7];', 'if (i > 2) return x;']);
    const gives = () => r.pick(['x', 'x > 1', 'x + k', '[x, i]', '!x', 'k', 'n0 + i', 'x === l[i]', e.any(), `(c, ${e.any()})`]);
    const f = (first = '') => r.pick([
      () => `(${first}x, i) => { ${act()} return ${gives()}; }`,
      () => `(${first}x, i, l2) => { ${act()} return ${r.pick(['l2 === l', 'l2?.length', gives()])}; }`,
      () => `function (${first}x, i) { ${act()} return ${r.pick(['this === undefined', 'arguments.length', gives()])}; }`,
      () => `(${first}...[x, i]) => ${gives()}`,
      () => `(${first}x, i = 5) => { let j = i; k++; return () => j + k; }`,
      () => `(${first}x, i) => [1, 2].map((y) => ${r.pick(['y + i', 'y * k', '[x, y]', 'k++'])})`,
    ])();
    const call = () => r.pick([
      () => `l${r.pick(['', '?'])}.${r.pick(['map', 'filter', 'forEach', 'some', 'every', 'find', 'findIndex'])}(${f()})`,
      () => `l${r.pick(['', '?'])}.reduce((acc, x, i) => { ${act()} return acc + ${r.pick(["(typeof x === 'function' ? 'fn' : x)", "',' + typeof x", 'i', 'k'])}; }${r.pick(['', ', 0', ", 's'", ', n0', `, ${e.num()}`, `, ${e.str()}`])})`,
      () => `l.sort((x, i) => ${r.pick(['x - i', 'i - x', '0', '(String(x) < String(i) ? -1 : String(x) > String(i) ? 1 : 0)'])})`,
      () => `l.map(${f()}).filter((x) => ${r.pick(['x', 'x > k', 'true'])}).length`,
    ])();
    return `class class1 extends Array {} let k = ${r.int(5)}, c = 0;
const show = (v) => (typeof v === 'function' ? v() : Array.isArray(v) ? [v.constructor.name, v.length, ...v.map((x) => (typeof x === 'function' ? x() : x))] : v);
for (let l of [${Array.from({ length: 4 }, () => r.pick(lists)).join(', ')}]) {
  c++;
${Array.from({ length: 2 + r.int(3) }, () => `  try { LOG(show(${call()}), k, l); } catch (x) { caught(x); }`).join('\n')}
}
function* walk(l) { const got = yield l.map((x) => x + k); yield l.filter((x) => x !== got); }
const it = walk([1, 2, 3]); LOG(it.next().value, it.next(2).value, k, c);`;
  },
  // Methods that have one function in the program, on objects that get another now and then; and names as an index.
  methods(r, e) {
    const change = r.pick(['m1.only = (x) => [0, x];', 'delete m2.only;', 'M.prototype.only = function (x) { return [this.v, x, 1]; };', 'Object.setPrototypeOf(m1, { only: () => 2 });', 'm1 = { only: (...x) => x.length };', 'm1 = null;', 'M.prototype.only = 5;', 'Object.defineProperty(m1, "only", { get: () => { LOG("get"); return (x) => -x; } });', '']);
    const args = () => r.pick(['i', 'n0, i', '', '...[i, 2, 3]', '(m1 = m2, i)', e.any(), 'i, ' + e.any()]);
    return `class M { #p = 3; constructor(v) { this.v = v; } only(x, y = this.#p) { ${r.pick(['', 'this.v++;', 'this.#p += 1;', 'n0 += 1;'])} return ${r.pick(['this.v + x + y', '[this === m1, x, y]', 'arguments.length + y', 'x > 0 && x < 40 ? this.only(x - 1) : y', 'typeof this'])}; } self() { return this; } static only2(x) { return [this === M, x]; } async late1(x) { return x; } }
const was = M.prototype.only, util = { pick1: (x, k) => x?.[k], fold1(l) { let t = 0; for (const x of l) t += this.pick1(x, 'v') ?? 1; return t; } };
let m1 = new M(${r.pick(['1', 'n0', 'a0', 's0'])}), m2 = new M(2);
for (let i = 0; i < 4; i++) {
  for (const m of [m1, m2, m1?.self?.()]) { try { LOG(m.only(${args()}), i); } catch (x) { caught(x); } }
  if (i === ${r.int(4)}) { try { ${change} } catch (x) { caught(x); } }
  try { LOG(m1.only(${args()}), M.only2(i), util.fold1([m1, m2, null, 3])); } catch (x) { caught(x); }
}
M.prototype.only = was; m2.late1(n1).then((x) => LOG('late', x));
const keys = ['x', 'y', 'v', 'length', '0', 0, 'only', ${r.pick(["'to' + 'String'", 'n2', 's0', "'constructor'"])}], things = [{ x: 1, y: 2 }, { y: 3, x: 4 }, m2, [5, 6], 'ab', Object.assign([7], { x: 8 }), Object.create({ x: 'far' }), { get x() { return 'got'; } }, 4];
for (let i = 0; i < 24; i++) { const t = things[(i * ${1 + r.int(5)}) % things.length], k = keys[(i ${r.pick(['>> 1', '* 3', '% 2', '+ n2 >>> 0'])}) % keys.length]; const got = t[k]; LOG(typeof got === 'function' ? 'function' : got, util.pick1(t, 'x')); ${r.pick(['', "if (i === 9) delete things[0].x;", "if (i === 7) things[1].x = 'new';", 'if (i === 5) Object.freeze(things[0]);'])} }`;
  },
};

export const kinds = Object.keys(KINDS);

/// `shape` is how the header and the blocks stand: in the module, in a
/// function, or in a function that is run for rounds.
export function generate(seed, loop = false, only = null) {
  const r = rng(seed * 2 + (loop ? 1 : 0));
  const head = header(r, loop);
  const e = exprs(r, scope());
  const names = only ?? kinds;
  const count = loop ? 3 + r.int(3) : 5 + r.int(4);
  const blocks = Array.from({ length: count }, (_, i) => {
    // What shortcuts are about goes into every program that runs for rounds.
    const kind = loop && !only && i < 2 ? ['shapes', 'keep'][i] : r.chance(0.3) && !only ? 'expr' : r.pick(names);
    const body = KINDS[kind](r, e);
    const wrap = r.pick(['block', 'block', 'block', 'arrow', 'closure']);
    const inner = wrap === 'block' ? body : wrap === 'arrow' ? `(() => {\n${body}\n})();` : `const later = function () {\n${body}\n}; later.call(${r.pick(['undefined', 'o', 'null'])});`;
    return { kind, text: `try {\n${inner}\n} catch (x) { caught(x); }` };
  });
  const shape = loop ? 'loop' : r.pick(['module', 'main', 'main']);
  return { seed, loop, shape, head, blocks };
}

export function source(p, keep = p.blocks.map((_, i) => i)) {
  const body = keep.map((i) => `LOG('#${i} ${p.blocks[i].kind}');\n${p.blocks[i].text}`).join('\n') + '\n' + STATE;
  if (p.shape === 'module') return `${p.head}\n${body}\n`;
  if (p.shape === 'main') return `function main() {\n${p.head}\n${body}\n}\nmain();\n`;
  return `${PRE}\nglobalThis.step = function (R) {\nfresh();\n${p.head}\n${body}\n};\n`;
}
