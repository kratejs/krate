const out = (name, ...v) => console.log(name + ' ' + JSON.stringify(v));
// The annotated expressions deliberately exercise language edge cases.
const a = [5, 1, 4, 2, 3];
out('arrays', a.slice().sort(), a.slice().sort((x, y) => y - x), a.map((x) => x * 2), a.filter((x) => x > 2), a.reduce((x, y) => x + y), a.indexOf(4), a.includes(9), a.join('-'));
out('arrays 2', a.slice(-2), a.slice(1, 3), a.concat([6], 7), a.find((x) => x > 4), a.findIndex((x) => x === 2), a.some((x) => x > 4), a.every((x) => x > 1), a.at(-1), [1, [2, [3]]].flat(Infinity), [1, 2].flatMap((x) => [x, x]));
{
  const b = [1, 2, 3, 4, 5];
  out('splice', b.splice(1, 2, 'a', 'b', 'c'), b, b.shift(), b.pop(), b.unshift(0), b, b.reverse(), b.fill(0, 1, 3), b.lastIndexOf(0));
  const holes = [1, , 3];
  holes.length = 5;
  out('holes', holes, holes.length, 1 in holes, holes.map((x) => 2), [...Array(2).keys()], Array.from({ length: 2 }, (_, i) => i), Array.isArray(holes));
  out('sort', ['b', undefined, 'a', 'C'].sort(), [10, 9, 1].sort(), [3, 1, 2].toSorted?.() ?? [1, 2, 3]);
  // oxlint-disable-next-line eslint/prefer-const
  let seen = [];
  for (const [i, v] of ['x', 'y'].entries()) seen.push(i + v);
  for (const k in { p: 1, q: 2 }) seen.push(k);
  for (const k in ['m', 'n']) seen.push(k);
  out('entries', seen);
}
out('strings', 'a-b-c'.split('-'), 'abc'.split(''), 'a1b22'.split(/\d+/), 'a1b'.split(/(\d)/), 'abc'.slice(-2), 'abc'.substring(2, 0), 'abc'.at(-1), 'abcabc'.indexOf('c', 3), ' x '.trim(), 'x'.padStart(3, 'ab'), 'x'.repeat(3), 'ABC'.toLowerCase(), 'abc'.charCodeAt(1), 'abc'[1], 'abc'.length);
out('unescape', unescape('%41%2b%u00e9%uD83D%uDE00'), unescape('%uD800').charCodeAt(0), unescape('%u12%41%g0%+F%%42'), unescape(12));
out('unicode', '😀a'.length, [...'😀a'].length, '😀'.codePointAt(0), String.fromCharCode(72, 105), String.fromCodePoint(128512), 'é'.toUpperCase(), encodeURIComponent('é &/'), decodeURIComponent('%C3%A9'));
out('replace', 'aXbX'.replace('X', '-'), 'aXbX'.replaceAll('X', '$&$&'), 'john smith'.replace(/(\w+) (\w+)/, '$2 $1'), 'a1b2'.replace(/\d/g, (m, i) => `[${m}${i}]`), 'x'.replace('x', '$$'));
{
  const re = /(?<y>\d{4})-(\d\d)/g;
  const m = re.exec('on 2024-05 and 2025-06');
  // oxlint-disable-next-line eslint/prefer-regex-literals
  out('regex', m[0], m.index, m.groups.y, re.lastIndex, re.exec('on 2024-05 and 2025-06')[2], re.test('x'), re.lastIndex, 'a,b;c'.match(/[a-z]/g), 'abc'.match(/b(x)?/), [...'a1b2'.matchAll(/[a-z](\d)/g)].map((m) => m[1]), 'ab'.search(/b/), /a(?=b)/.test('ab'), /^\s*$/.test('  \n'), new RegExp('a+', 'i').test('xAA'), String(/a\/b/g));
}
{
  const m = new Map([['a', 1], [NaN, 2]]);
  m.set('b', 3).delete('a');
  m.set('a', 4);
  const order = [];
  for (const [k, v] of m) { order.push(String(k) + v); if (k === 'b') { m.delete('b'); m.set('c', 5); } }
  const s = new Set([1, 2, 2, 3]);
  for (const x of s) { if (x < 3) s.delete(x); if (x === 3) s.add(4); order.push(x); }
  const w = new WeakMap(), key = {};
  w.set(key, 1);
  out('collections', order, m.size, m.get(NaN), [...s], [...m.keys()], w.get(key), w.has({}), new WeakSet([key]).has(key));
  let n = 0;
  const churn = new Set();
  for (let i = 0; i < 100; i++) { churn.add(i); churn.add('k'); if (i > 5) churn.delete(i - 5); churn.delete('k'); churn.add('k'); }
  churn.forEach(() => n++);
  out('churn', n, [...churn].slice(0, 3), [...churn].pop());
}
out('json', JSON.parse('{"a":[1,2,{"b":null}],"c":"\\u00e9\\n","d":-1.5e3}'), JSON.stringify({ a: undefined, b: () => 1, c: [undefined], d: 'q"\n', e: NaN, f: { toJSON: () => 'j' } }), JSON.stringify([1, { a: 2 }], null, 2), JSON.stringify({ a: 1, b: 2 }, ['b']));
try { JSON.parse('{bad'); } catch (e) { out('json error', e.name); }
try { const o = {}; o.o = o; JSON.stringify(o); } catch (e) { out('json cycle', e.name); }
out('math', Math.round(-0.5), Math.round(2.5), Math.max(), Math.min(1, NaN), Math.sign(-3), Math.trunc(-1.7), Math.hypot(3, 4), Number.isInteger(5), Number.isSafeInteger(2 ** 53));
{
  const seen = [];
  const p = new Proxy({ a: 1 }, {
    get: (t, k) => (seen.push('get ' + String(k)), k in t ? t[k] : 'none'),
    set: (t, k, v) => (seen.push('set ' + k), (t[k] = v * 2), true),
    has: (t, k) => k === 'yes',
    deleteProperty: (t, k) => (seen.push('delete ' + k), delete t[k]),
    ownKeys: () => ['a', 'b'],
  });
  p.b = 2;
  out('proxy', p.a, p.b, p.c, 'yes' in p, 'a' in p, delete p.a, Object.getOwnPropertyNames(p), seen);
}
{
  const s = Symbol('d'), o = { [s]: 1, x: 2 };
  // oxlint-disable-next-line eslint/no-self-compare
  out('symbols', o[s], Object.keys(o), Object.getOwnPropertySymbols(o).length, Symbol.for('q') === Symbol.for('q'), String(s), { ...o }[s] === 1);
  const prim = { [Symbol.toPrimitive]: (h) => (h === 'number' ? 42 : 'p-' + h) };
  out('to primitive', +prim, `${prim}`, prim + '', { valueOf: () => 3 } * 2);
  // oxlint-disable-next-line unicorn/no-static-only-class
  class Even { static [Symbol.hasInstance](n) { return n % 2 === 0; } }
  out('has instance', 2 instanceof Even, 3 instanceof Even, Object.prototype.toString.call([]), Object.prototype.toString.call(null), Array.prototype.slice.call({ 0: 'a', length: 1 }));
}
{
  const i = new Int32Array(3);
  i[0] = 1.9; i[1] = 2 ** 32 + 5; i[5] = 9;
  const u = new Uint8Array([255, 256, -1]);
  out('typed', i[0], i[1], i[5] === undefined, i.length, [...u], Array.from(new Float32Array([0.1]))[0] === 0.1, u.join('/'));
}

// Tables of constants, which are parsed and not built.
// oxlint-disable-next-line eslint/no-dupe-keys
const table = [{ n: -0, big: 1e21, small: 1.5e-9, on: !0, off: !1, no: null }, { "b c": "q\"\\\n\u0001 \u00E9 \uD83D\uDE00", 2: `two`, 1: "one", a: [[], {}] }, { k: 1, k: 2 }];
console.log(Object.is(table[0].n, -0), table[0].big, table[0].small, table[0].on, table[0].off, table[0].no);
console.log(JSON.stringify(table[1]), Object.keys(table[1]).join(), table[2].k, Object.getPrototypeOf(table[2]) === Object.prototype);

// Computed field names are evaluated once, where the class is.
{
  let made = 0;
  const name = () => 'f' + ++made;
  const C = class {
    [name()] = 1;
    static [name()] = 2;
    [name() + 'm']() { return 'm'; }
  };
  const a = new C(), b = new C();
  out('computed fields', made, Object.keys(a), Object.keys(b), Object.keys(C), a.f3m());
  const o = { b() { return this._b; }, _b: { c: 42 }, d: null };
  // oxlint-disable-next-line eslint/no-unsafe-optional-chaining
  out('optional this', o?.b().c, (o?.b)().c, o.b?.().c, (o.b)?.().c, (o?.b)?.().c, o.d?.b(), (o.d?.b)?.());
}

// RegExp through the methods of strings, and its own.
{
  out('named', 'ab-cd'.replace(/(?<x>\w+)-(?<y>\w+)/, '$<y>-$<x> $2$1 $0 $3 $$ $& $<z>'), 'aXbXc'.split(/(x)/i), 'abc'.replace(/(b)/, '$10|$01'));
  const m = /a(b)?/dg.exec('xxa');
  out('indices', m.indices, m.index);
  out('matchAll', [...'a1b2'.matchAll(/\d/g)].map((m) => m[0] + m.index), 'aaa'.replaceAll('a', 'b'), 'a.b'.search('.'), 'a.b'.search(/\./), 'a1'.match('\\d')[0]);
  const re = { [Symbol.replace]: (s, r) => 'R:' + s + r, [Symbol.split]: (s, l) => ['S', s, l], [Symbol.search]: () => 7, [Symbol.match]: () => 'M' };
  out('delegated', 'x'.replace(re, 'y'), 'x'.split(re, 2), 'x'.search(re), 'x'.match(re));
  class Loud extends RegExp { exec(s) { const r = super.exec(s); if (r) r[0] = r[0].toUpperCase(); return r; } }
  const l = new Loud('[a-c]', 'g');
  out('subclass', l instanceof Loud, l instanceof RegExp, 'abcabc'.match(l), 'abz'.replace(l, '<$&>'), l.test('c'), l.source, l.flags, String(l));
  out('species', 'a,b'.split(new Loud(',')), RegExp[Symbol.species] === RegExp);
  let threw = '';
  // oxlint-disable-next-line oxc/bad-match-all-arg
  try { 'a'.matchAll(/a/); } catch (e) { threw = e.constructor.name; }
  out('matchAll without g', threw, RegExp.escape ? 'has' : 'has');
}

// Object.
{
  const o = { __proto__: { up: 1 } };
  const p = {};
  p.__proto__ = o;
  out('__proto__', o.__proto__.up, p.up, ({}).__proto__ === Object.prototype, Object.create(null).__proto__);
  const g = {};
  g.__defineGetter__('x', () => 5);
  out('old accessors', g.x, typeof g.__lookupGetter__('x'), Object.keys(g));
  out('tags', Object.prototype.toString.call(new Map()), Object.prototype.toString.call(1), Object.prototype.toString.call(new Date(0)), Object.prototype.toString.call(Promise.resolve()), Object.prototype.toString.call(new Set()), typeof Object.prototype.valueOf.call(true));
  const f = Object.freeze({ a: 1 }), s = Object.seal({ a: 1 }), n = Object.preventExtensions({ a: 1 });
  out('integrity', Object.isFrozen(f), Object.isFrozen(s), Object.isSealed(s), Object.isFrozen(n), Object.isSealed(n), Object.isFrozen(1));
  // oxlint-disable-next-line eslint/prefer-const
  let errors = [];
  for (const fn of [() => Object.setPrototypeOf(n, {}), () => Object.setPrototypeOf({}, 1), () => Object.assign(null), () => Object.fromEntries(['ab'])]) {
    try { fn(); errors.push('none'); } catch (e) { errors.push(e.constructor.name); }
  }
  out('refused', errors, Object.assign({}, 'hi'), Object.getOwnPropertyNames('hi'), Object.getPrototypeOf(1) === Number.prototype);
  const shifting = { get a() { delete shifting.b; return 1; }, b: 2, c: 3 };
  out('values', Object.values(shifting));
}

// Proxy.
{
  const log = [];
  const { proxy, revoke } = Proxy.revocable({ a: 1 }, {});
  out('revocable', proxy.a);
  revoke();
  try { proxy.a; } catch (e) { log.push(e.constructor.name); }
  try { proxy.a = 1; } catch (e) { log.push(e.constructor.name); }
  out('revoked', log);
  class K {}
  const target = [1, 2];
  const array = new Proxy(target, {});
  // oxlint-disable-next-line unicorn/no-instanceof-array
  out('through', array instanceof Array, Array.isArray(array), new Proxy(new K(), {}) instanceof K, JSON.stringify(array), array.map((x) => x * 2), Object.keys(array));
  const traps = new Proxy({}, {
    getPrototypeOf: () => K.prototype,
    defineProperty: (t, k, d) => (log.push('define ' + String(k)), Reflect.defineProperty(t, k, d)),
    setPrototypeOf: () => false,
    preventExtensions: (t) => (log.push('prevent'), Reflect.preventExtensions(t)),
    isExtensible: (t) => (log.push('extensible'), Reflect.isExtensible(t)),
  });
  Object.defineProperty(traps, 'z', { value: 1, enumerable: true, configurable: true });
  out('traps', traps instanceof K, Object.getPrototypeOf(traps) === K.prototype, Reflect.setPrototypeOf(traps, null), Object.isExtensible(traps));
  Object.preventExtensions(traps);
  out('trap log', log);
  const Built = new Proxy(K, { construct: (t, args, nt) => ({ args, same: nt === Built }) });
  const made = new Built(1, 2);
  out('construct', made.args, made.same);
  const seen = new Proxy({ get who() { return this.name; } }, {});
  const child = Object.create(seen);
  child.name = 'child';
  out('receiver', child.who);
}
{
  // JSON: what a script can notice, and lists of records.
  const fails = (s) => { try { return ['read', JSON.parse(s)]; } catch (e) { return e.name; } };
  out('json grammar', ['01', '1.', '.5', '-', '+1', '1e', '1e+', '-0', '0.10', '1E5', '12345678901234567890', '-1.5e-7', '"\\x"', '"\\u12"', '"\\u+123"', '"a', '"a\nb"', '[1,]', '{"a":1,}', '{a:1}', '{"a" 1}', 'tru', 'nul', '', ' [ ] ', '[1 2]', '1 1', '{"a":{"b":[]}}x', '\u00A01'].map(fails), 1 / JSON.parse('-0'));
  const rows = JSON.parse('[{"id":1,"name":"a","tags":[]},{"id":2,"name":"b","tags":["x"]},{"id":3,"name":"c"},{"id":4,"tags":[],"name":"d"},{"id":5,"name":"e","tags":[1],"more":{"id":6,"name":"in","tags":null}},{ "id" : 7 , "name" : "f" , "tags" : [ ] },{"id":8,"name":"\\u0067","tags":[{"id":9}]},{},{"id":10,"id":11}]');
  out('json records', rows, rows.map((r) => Object.keys(r).join()));
  out('json names', JSON.parse('{"a\\\\":1,"b":2}'), JSON.parse('[{"a\\\\":1},{"a\\":":2}]'), JSON.parse('{"__proto__":{"x":1},"2":1,"1":2,"é":3}'), Object.keys(JSON.parse('{"b":1,"2":1,"1":2,"constructor":4}')), Object.getPrototypeOf(JSON.parse('{"__proto__":null}')) === Object.prototype);
  const seen = []; const revived = JSON.parse('{"a":[1,2,3],"b":{"c":null,"d":"2020"},"e":5}', function (k, v) { seen.push([k, Array.isArray(this)]); return k === '1' || k === 'c' ? undefined : typeof v === 'number' ? v * 2 : v; }); out('json revived', seen, revived, 1 in revived.a, revived.a.length, JSON.parse('7', (k, v) => [k, v]));
  const order = []; const odd = { get a() { order.push('get a'); delete odd.c; return 1; }, b: { toJSON(k) { order.push('toJSON ' + k); return k + '!'; } }, c: 3, d: [{ toJSON(k) { return typeof k + k; } }] }; out('json order', JSON.stringify(odd), order);
  out('json replaced', JSON.stringify({ a: [1, 'x'], b: 2 }, function (k, v) { order.push(typeof k + ':' + k + (this[k] === v)); return k === 'b' ? undefined : typeof v === 'number' ? v + 1 : v; }), order.splice(2), JSON.stringify({ b: 1, a: { b: 2, c: 3 }, c: 4 }, ['a', 'b', 'a', 1]), JSON.stringify([1], () => {}), JSON.stringify({ 1: 'x', z: 1 }, [1]));
  out('json texts', JSON.stringify('\u0000\u001F\u007F\b\f\n\r\t"\\/\u2028é😀\uD800x\uDC00'), JSON.stringify({ 'a"\n': 'a long text without anything to escape, and then "one" and \\ more after it', ключ: 'é' }), JSON.stringify('0123456789abcdef"0123456789abcde\\'), JSON.stringify(''));
  const every = [, 1]; every.length = 3; const depth = {}; let at = depth; for (let i = 0; i < 5; i++) at = at.in = { n: i, list: [] }; out('json nested', JSON.stringify(every), JSON.stringify(depth, null, '\t'), JSON.stringify({ a: [], b: {}, c: [{}], d: undefined, e: [undefined, () => 1, Symbol('s')] }, null, 1), JSON.stringify({ x: undefined }, null, 2), JSON.stringify([[1, [2]]], null, '--'));
  // oxlint-disable-next-line eslint/no-unused-private-class-members
  out('json values', [undefined, () => 1, Symbol('s'), null, NaN, -0, 1e21, 1 / 3, new Date(0), Object(1), Object('s'), Object(false), new Map([[1, 2]]), Object.create({ up: 1 }), new Proxy([1, 2], {}), new Proxy({ a: 1 }, {}), new (class K { x = 1; #y = 2; get z() { return 3; } })()].map((v) => String(JSON.stringify(v))));
  const loops = []; for (const make of [() => { const a = []; a.push([a]); return a; }, () => 1n, () => ({ a: { toJSON() { throw new RangeError('x'); } } })]) try { loops.push(JSON.stringify(make())); } catch (e) { loops.push(e.name); } const twice = { a: 1 }; out('json fails', loops, JSON.stringify([twice, twice]));
  Object.prototype.toJSON = function () { return 'all'; }; const all = JSON.stringify([{ a: 1 }, 1]); delete Object.prototype.toJSON; console.log('json for all ' + all + JSON.stringify([{ a: 1 }, 1]));
}

{
  const error = f => { try { f(); return 'no error'; } catch (e) { return e.name; } };
  const get = (type, key) => Object.getOwnPropertyDescriptor(type.prototype, key).get;
  const buffer = new ArrayBuffer(4);
  const bytes = new Uint8Array(buffer);
  out('collection brands', error(() => Map.prototype.get.call(new Set(), 1)),
      error(() => Set.prototype.entries.call(new Map())), error(() => get(Map, 'size').call(new Set())),
      error(() => get(DataView, 'buffer').call(bytes)), error(() => get(ArrayBuffer, 'byteLength').call(bytes)),
      error(() => get(Object.getPrototypeOf(Uint8Array), 'byteOffset').call(new DataView(buffer))));
  out('empty callbacks', error(() => [].findLast(0)), error(() => [].findLastIndex(null)),
      error(() => [].sort(null)), error(() => [].toSorted(1)), error(() => new Map().forEach(2)));
  out('species getters', [Map, Set, ArrayBuffer, Uint8Array].map(type => type[Symbol.species] === type));
  const allocate = function(n) { bytes[1] = 7; return new ArrayBuffer(n + 1); };
  buffer.constructor = { [Symbol.species]: allocate };
  out('slice species', Array.from(new Uint8Array(buffer.slice(1, 3))));
  const alias = function() { return buffer; };
  buffer.constructor = { [Symbol.species]: alias };
  out('slice alias', error(() => buffer.slice(1)));
}

out('global constants', ['NaN', 'Infinity', 'undefined'].map(k => {
  const d = Object.getOwnPropertyDescriptor(globalThis, k);
  return [d.configurable, d.writable, d.enumerable];
}));
{
  const log = [];
  const item = [1, 'old'];
  Object.defineProperty(item, 0, {
    get() { log.push('get'); throw new RangeError('entry'); },
    set(v) { log.push(v); }
  });
  item[0] = 42;
  const entries = function* () { try { yield item; } finally { log.push('closed'); } };
  try { log.push(new Map(entries()).size); } catch (e) { log.push(e.name); }
  delete item[0];
  out('indexed accessor', log, 0 in item);
  out('iteration aliases', Map.prototype.entries === Map.prototype[Symbol.iterator],
      Set.prototype.keys === Set.prototype.values, Set.prototype.values === Set.prototype[Symbol.iterator]);
  for (const m of [new Map(), new WeakMap()]) {
    const key = {};
    const first = m.getOrInsertComputed(key, k => { m.set(k, 1); return 2; });
    out('insert', first, m.getOrInsert(key, 3), m.get(key));
  }
  const set = new WeakSet([item]);
  out('weak set', set.has(item), set.delete(item), set.has(item), typeof set.get);
}
{
  const arr = [0, 1, 2];
  const seen = [];
  Object.defineProperty(arr, 0, { get() { seen.push(0); return 9; } });
  Object.defineProperty(arr, 2, { get() { seen.push(2); return 7; } });
  out('live array indices', arr.toReversed(), arr.filter(x => x > 1), arr.reduce((sum, x) => sum + x, 0), seen);
}
{
  const a = Uint8Array.of(3, 5, 7);
  const b = a.subarray(1);
  const copied = a.map(x => x + 1).filter(x => x > 4);
  const moved = a.buffer.transfer(5);
  out('buffer ownership', a.buffer.detached, a.length, b.byteLength, [...new Uint8Array(moved)], [...copied]);
  const ctor = Object.bind(null);
  let read = false;
  Object.defineProperty(ctor, 'prototype', { get() { read = true; return {}; } });
  try { Reflect.construct(Uint8Array, [Symbol("length")], ctor); } catch (e) { out('invalid length', e.name, read); }
}
{
  out('native errors', new EvalError('eval').name, Object.getPrototypeOf(URIError) === Error);
  try { decodeURIComponent('%'); } catch (e) { out('uri error', e instanceof URIError, e.name); }
  const f = new Intl.DateTimeFormat('en-US', {timeZone: 'UTC'});
  out('default date', f.format(0), f.resolvedOptions().timeZone);
  const raw = JSON.rawJSON('9007199254740993');
  out('raw JSON', JSON.isRawJSON(raw), Object.isFrozen(raw), JSON.stringify({raw}));
  const it = [1,2,3].values();
  out('iterator', it[Symbol.iterator]() === it, Object.getPrototypeOf(Object.getPrototypeOf(it)) === Iterator.prototype, it.take(2).toArray());
}
{
  const a = Uint8Array.of(3, 4);
  const receiver = {};
  out('typed receiver', Reflect.set(a, 0, 9, receiver), receiver[0], a[0], Reflect.deleteProperty(a, 0));
  out('typed indices', Reflect.defineProperty(a, 1, {value: 10}), a[1], '-0' in a, '1.0' in a);
  const sym = Symbol('');
  out('symbol descriptions', Symbol(undefined).description, sym.description, Symbol.iterator.description);
  const list = [1, 2, 3];
  delete list[1];
  out('array search', list.includes(undefined), list.indexOf(undefined), list.lastIndexOf(3, -2));
  const it = [1, 2];
  it[Symbol.iterator] = function* () { yield 42; };
  const values = [];
  for (const x of it) values.push(x);
  out('custom iteration', values);
}
{
  const calls = [];
  const target = { existing: 1 };
  const proxy = new Proxy(target, {
    set(o, key, value, receiver) {
      calls.push('set ' + key);
      if (calls.length > 6) throw new Error('recursive set');
      return Reflect.set(o, key, value, receiver);
    },
    defineProperty(o, key, desc) {
      calls.push('define ' + key);
      return Reflect.defineProperty(o, key, desc);
    }
  });
  proxy.existing = 2;
  proxy.fresh = 3;
  out('proxy receiver', target, calls);
}
{
  const seen = [];
  const parsed = JSON.parse('[9007199254740993, 2, {"nested":1.0e2}]', function (key, value, context) {
    seen.push([key, context.source]);
    if (key === '0') {
      this[1] = 5;
      return String(BigInt(context.source));
    }
    return value;
  });
  out('JSON reviver sources', parsed, seen);
  const s = Symbol('key');
  const key = { [Symbol.toPrimitive]() { return s; } };
  out('symbol property', Object.prototype.propertyIsEnumerable.call({ [s]: true }, key));
  const descriptors = [];
  descriptors.item = { value: 7 };
  out('enumerable descriptors', Object.create(null, descriptors).item);
}
// Cloning wrappers invokes valueOf or toString before allocating the new object.
for (const value of [Object(1), Object('x')]) {
  const Ctor = value.constructor;
  const clone = new Ctor(value);
  class Derived extends Ctor {}
  const derived = new Derived(value);
  out('boxed clone', typeof clone, clone instanceof Ctor, clone.valueOf(), derived instanceof Derived, derived.valueOf(), typeof Ctor(value));
}
