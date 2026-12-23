const out = (name, ...v) => console.log(name + ' ' + JSON.stringify(v));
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
  let seen = [];
  for (const [i, v] of ['x', 'y'].entries()) seen.push(i + v);
  for (const k in { p: 1, q: 2 }) seen.push(k);
  for (const k in ['m', 'n']) seen.push(k);
  out('entries', seen);
}
out('strings', 'a-b-c'.split('-'), 'abc'.split(''), 'a1b22'.split(/\d+/), 'a1b'.split(/(\d)/), 'abc'.slice(-2), 'abc'.substring(2, 0), 'abc'.at(-1), 'abcabc'.indexOf('c', 3), ' x '.trim(), 'x'.padStart(3, 'ab'), 'x'.repeat(3), 'ABC'.toLowerCase(), 'abc'.charCodeAt(1), 'abc'[1], 'abc'.length);
out('unicode', '😀a'.length, [...'😀a'].length, '😀'.codePointAt(0), String.fromCharCode(72, 105), String.fromCodePoint(128512), 'é'.toUpperCase(), encodeURIComponent('é &/'), decodeURIComponent('%C3%A9'));
out('replace', 'aXbX'.replace('X', '-'), 'aXbX'.replaceAll('X', '$&$&'), 'john smith'.replace(/(\w+) (\w+)/, '$2 $1'), 'a1b2'.replace(/\d/g, (m, i) => `[${m}${i}]`), 'x'.replace('x', '$$'));
{
  const re = /(?<y>\d{4})-(\d\d)/g;
  const m = re.exec('on 2024-05 and 2025-06');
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
  out('symbols', o[s], Object.keys(o), Object.getOwnPropertySymbols(o).length, Symbol.for('q') === Symbol.for('q'), String(s), { ...o }[s] === 1);
  const prim = { [Symbol.toPrimitive]: (h) => (h === 'number' ? 42 : 'p-' + h) };
  out('to primitive', +prim, `${prim}`, prim + '', { valueOf: () => 3 } * 2);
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
const table = [{ n: -0, big: 1e21, small: 1.5e-9, on: !0, off: !1, no: null }, { "b c": "q\"\\\n\u0001 \u00e9 \ud83d\ude00", 2: `two`, 1: "one", a: [[], {}] }, { k: 1, k: 2 }];
console.log(Object.is(table[0].n, -0), table[0].big, table[0].small, table[0].on, table[0].off, table[0].no);
console.log(JSON.stringify(table[1]), Object.keys(table[1]).join(), table[2].k, Object.getPrototypeOf(table[2]) === Object.prototype);
