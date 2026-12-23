// What the language does, printed. Node and the compiled module must agree.
const out = (name, ...v) => console.log(name + ' ' + JSON.stringify(v));

{
  // Closures of loops, and captured variables that change later.
  const fs = [];
  for (let i = 0; i < 3; i++) fs.push(() => i++);
  fs[0]();
  out('loop closures', fs.map((f) => f()));
  let n = 1;
  const read = () => n;
  n = 2;
  out('late write', read());
  const later = () => after;
  const after = 5;
  out('late const', later());
  const of = [];
  for (const x of [1, 2, 3]) of.push(() => x * 2);
  out('of closures', of.map((f) => f()));
}
{
  function outer() {
    return inner() + self(3);
    function inner() { return hoisted; }
    function self(n) { return n ? n + self(n - 1) : 0; }
    var hoisted;
  }
  out('hoisting', String(outer()));
  const fact = function f(n) { return n < 2 ? 1 : n * f(n - 1); };
  out('named expression', fact(5), fact.name, (() => {}).name, fact.length);
}
{
  const { a, b: { c = 7, ...d }, ...rest } = { a: 1, b: { e: 2, f: 3 }, g: 4, h: 5 };
  const [x, , y = 9, ...z] = [1, 2, undefined, 4, 5];
  out('patterns', a, c, d, rest, x, y, z);
  let p = 1, q = 2;
  [p, q] = [q, p];
  const o = {};
  ({ p: o.first, q: o['second'], r: o.third = 3 } = { p, q });
  out('assign patterns', p, q, o);
  const f = ({ a = 1, b } = {}, [c] = [3], ...r) => [a, b, c, r];
  out('parameter patterns', f(), f({ b: 2 }, 'xy', 4, 5));
}
{
  const log = [];
  const run = (how) => {
    for (let i = 0; i < 3; i++) {
      try {
        log.push('t' + i);
        if (how === 'continue' && i === 0) continue;
        if (how === 'break' && i === 1) break;
        if (how === 'return' && i === 1) return 'r';
        if (how === 'throw' && i === 1) throw new Error('e');
      } catch (e) {
        log.push(e.message);
        if (i === 1) return 'caught';
      } finally {
        log.push('f' + i);
      }
    }
    return 'end';
  };
  for (const how of ['continue', 'break', 'return', 'throw']) log.push(run(how));
  out('finally', log);
  const over = () => { try { return 1; } finally { return 2; } };
  const rethrow = () => { try { try { throw 1; } finally { log.push('x'); } } catch (e) { return e; } };
  out('finally wins', over(), rethrow());
}
{
  const seen = [];
  outer: for (let i = 0; i < 4; i++) {
    for (let j = 0; j < 4; j++) {
      if (j === 2) continue outer;
      if (i === 2) break outer;
      seen.push(i * 10 + j);
    }
  }
  block: { seen.push('in'); if (seen.length) break block; seen.push('never'); }
  let k = 0;
  do { k++; if (k === 2) continue; } while (k < 5);
  out('labels', seen, k);
  const pick = (v) => {
    const r = [];
    switch (v) {
      case 1: r.push('one');
      case 2: r.push('two'); break;
      default: r.push('other');
      case 3: r.push('three');
    }
    return r;
  };
  out('switch', pick(1), pick(2), pick(3), pick(4));
}
{
  class Animal {
    #name;
    static count = 0;
    static #made = [];
    kind = 'animal';
    make = () => this.#name + '!';
    constructor(name) { this.#name = name; Animal.count++; Animal.#made.push(name); }
    get name() { return this.#name; }
    set name(v) { this.#name = v.toUpperCase(); }
    speak() { return this.name + ' speaks'; }
    #secret() { return 's' + this.#name; }
    tell() { return this.#secret(); }
    static made() { return Animal.#made.length; }
    static has(o) { return #name in o; }
    static { this.block = this.count + 1; }
  }
  class Dog extends Animal {
    legs = 4;
    constructor(name) { super(name); this.sound = 'woof'; }
    speak() { return super.speak() + ' ' + this.sound; }
    get name() { return 'dog ' + super.name; }
  }
  class Puppy extends Dog {}
  const d = new Dog('rex'), p = new Puppy('bit');
  d.name;
  out('classes', d.speak(), p.speak(), d.make(), d.tell(), Animal.count, Animal.made(), Animal.block, Object.keys(p));
  out('class checks', p instanceof Animal, Animal.has(p), Animal.has({}), Puppy.name, typeof Dog, p.constructor.name);
  try { Dog(); } catch (e) { out('class call', e.constructor.name); }
  class E2 extends Error { constructor(m) { super(m); this.name = 'E2'; } }
  const e = new E2('bad');
  out('error class', String(e), e instanceof Error, e instanceof E2, e.message);
  class M extends Map { get2(k) { return this.get(k) * 2; } }
  out('map class', new M([[1, 2]]).get2(1), new M() instanceof Map);
}
{
  const o = { a: 1, get b() { return this.a + 1; }, set b(v) { this.a = v; }, ['c' + 1]: 3, m() { return this.b; }, 2: 'two', 1: 'one' };
  o.b = 10;
  out('object', o, o.m(), Object.keys(o), 'a' in o, delete o.a, 'a' in o, o?.x?.y.z, o.m?.(), o.n?.(1));
  const merged = { ...o, z: 1, ...null, ...'hi' };
  out('spread', merged, [...'héy', ...[1, 2]], Math.max(...[1, 5, 3]));
  const frozen = Object.freeze({ a: 1 });
  try { frozen.a = 2; } catch (e) { out('frozen', e.name, frozen.a); }
  const copy = Object.create(Object.getPrototypeOf(o), Object.getOwnPropertyDescriptors(o));
  out('descriptors', copy.b, Object.getOwnPropertyDescriptor(o, 'c1'), Object.entries({ x: 1 }), Object.fromEntries([['q', 1]]));
}
{
  let a = null, b = 0, c = 'x', d = { n: 1 };
  a ??= 5; b ||= 6; c &&= 'y'; d.n += 2; d.n **= 2; d['n']++; --d.n;
  out('assignments', a, b, c, d, d.n++, d.n, -d.n, +'3', ~5, 7 % 3, -7 % 3, 2 ** 10, 1 << 31, -1 >>> 28, 5 & 3 | 8 ^ 1);
  out('numbers', 0.1 + 0.2, 1e21, 1e-7, 123456789012345680000, 1 / 3, -0, 5e-324, (25).toString(2), (0.5).toFixed(0), (1.005).toFixed(2), (1234.5678).toFixed(1), Number(''), Number('0x1f'), Number('1x'), parseInt('12px'), parseFloat('3.14abc'));
  out('equality', null == undefined, null == 0, '1' == 1, NaN === NaN, Object.is(NaN, NaN), Object.is(0, -0), [1] == 1, 'b' > 'a', '10' < '9', 10 < 9, null >= 0, undefined >= 0);
  out('strings', 'a' + 1 + 2, 1 + 2 + 'a', `t${1 + 1}${null}${[1, [2, 3]]}`, [] + {}, 'x' + undefined);
  out('types', typeof null, typeof undefined, typeof missing, typeof 1, typeof 'a', typeof {}, typeof (() => 1), typeof Symbol(), void 0 === undefined);
  try { missing; } catch (e) { out('missing', e.name); }
  try { null.x; } catch (e) { out('null member', e.name); }
}
{
  function* count(n) { for (let i = 0; i < n; i++) { const got = yield i; if (got) i += got; } return 'done'; }
  const g = count(5);
  out('generator', g.next(), g.next(2), g.next(), g.next());
  function* two() { yield* [1, 2]; const r = yield* count(2); yield r; }
  out('delegation', [...two()]);
  function* safe() { try { yield 1; yield 2; } finally { yield 'cleanup'; } }
  const s = safe();
  out('return', s.next(), s.return(9), s.next(), s.next());
  const e = (function* () { try { yield 1; } catch (x) { yield 'got ' + x; } })();
  e.next();
  out('throw', e.throw('it'), e.next());
  const iterable = { *[Symbol.iterator]() { yield 'a'; yield 'b'; } };
  out('iterable', [...iterable], Array.from(iterable, (x, i) => x + i), new Set(iterable).size);
}
{
  const tag = (s, ...v) => s.raw.join('|') + v.join(',');
  out('tagged', tag`a${1}\n${2}c`, String.raw`\x${1}`);
  const args = function () { return [arguments.length, arguments[1]]; };
  out('arguments', args(1, 2, 3));
  const self = { v: 3, f() { return [1].map(() => this.v); }, g: function () { return this === undefined; } };
  const g = self.g;
  out('this', self.f(), g(), g.call(1), g.bind(undefined)());
  function Old(x) { this.x = x; }
  Old.prototype.get = function () { return this.x; };
  out('constructor function', new Old(4).get(), new Old(1) instanceof Old);
}

// Variables before their declarations.
function early(f) { try { return f() } catch (e) { return e.constructor.name } }
console.log(early(() => { x; let x = 1 }), early(() => { const f = () => y; const r = f(); const y = 2; return r }));
console.log(early(() => { const c = c + 1 }), early(() => { new K(); class K {} }), early(() => { hoisted(); let z; function hoisted() { return z } }));
console.log(early(() => { let u; return u }), early(() => { v; var v = 1; return v }), early(() => { let t = typeof w; let w; return t }));
console.log(early(() => later(2)));
const later = (n) => n + 1;
console.log(later(2), readLate());
function readLate() { return early(() => late) }
const late = "set";
console.log(readLate());

// A method is looked up before its arguments run.
const obj = { m(a) { return "old " + a } };
console.log(obj.m((obj.m = (a) => "new " + a, 1)), obj.m(2));
const order = [];
const probe = { get p() { order.push("get"); return (a) => order.push("call " + a) } };
probe.p((order.push("arg"), 1));
console.log(order.join());
console.log(early(() => obj.gone(order.push("evaluated"))), order.length);
console.log(early(() => null.f(order.push("not this"))), order.length);

// Recursion without end is an error that can be caught.
function down(n) { return down(n + 1) + 1 }
const loop = (n) => loop(n + 1);
const mutualA = () => mutualB(), mutualB = () => mutualA();
const nest = () => { let a = []; for (let i = 0; i < 100000; i++) a = [a]; return a };
const deep = () => { let o = {}; for (let i = 0; i < 100000; i++) o = { o }; return o };
const bounded = (f) => { try { f(); return "returned" } catch (e) { return e.constructor.name } };
console.log(bounded(() => down(0)), bounded(() => loop(0)), bounded(mutualA));
console.log(bounded(() => JSON.stringify(nest())), bounded(() => String(nest())), bounded(() => nest().flat(Infinity)));
console.log(bounded(() => JSON.stringify(deep())));
const again = () => [2, 1].sort(again);
console.log(bounded(again), bounded(() => ({ toString() { return "" + this } }) + ""));
const self = [1, 2]; self.push(self, [self]);
console.log(String(self), bounded(() => new RegExp("(".repeat(100000) + ")".repeat(100000))));
class Endless { get x() { return this.x } }
console.log(bounded(() => new Endless().x), bounded(async () => { await 0 }));
const count = (n) => n === 0 ? 0 : 1 + count(n - 1);
console.log(count(1000));

// Iterators are closed when a loop or a pattern leaves them early.
function source(log, n = 3) {
  let i = 0;
  return { [Symbol.iterator]() { return this }, next() { log.push("next"); return { done: i >= n, value: i++ } }, return() { log.push("return"); return {} } };
}
const closes = (f) => { const log = []; let out; try { out = f(log) } catch (e) { out = "threw " + e.message } console.log(out, log.join()) };
closes((l) => { for (const x of source(l)) break; return "break" });
closes((l) => { for (const x of source(l)) return "return" });
closes((l) => { for (const x of source(l)) throw new Error("body") });
closes((l) => { for (const x of source(l)) continue; return "all" });
closes((l) => { outer: for (const x of source(l, 1)) continue outer; return "own label" });
closes((l) => { outer: for (const y of [1, 2]) for (const x of source(l)) continue outer; return "outer label" });
closes((l) => { done: for (const x of source(l)) { try { break done } finally { l.push("finally") } } return "through finally" });
closes((l) => { for (const x of source(l)) { try { throw 1 } catch { break } } return "caught" });
closes((l) => { const [a] = source(l); return "first " + a });
closes((l) => { const [a, b, c, d] = source(l); return "past the end " + d });
closes((l) => { let a; [a] = source(l); return "assigned " + a });
closes((l) => { const [a, ...r] = source(l); return "rest " + r });
closes((l) => { const [a = fail()] = source(l, 0); return "empty" });
closes((l) => { const [{ x }] = { [Symbol.iterator]: () => ({ next: () => ({ value: null }), return: () => (l.push("return"), {}) }) }; return x });
closes((l) => { const t = { set p(v) { throw new Error("setter") } }; [t.p] = source(l); return "" });
closes((l) => { for (const x of source(l)) fail(); });
closes((l) => { const gen = (function* () { try { yield 1; yield 2 } finally { l.push("finally") } })(); for (const x of gen) break; return "generator" });
closes((l) => { const outer = (function* () { for (const x of source(l)) yield x })(); outer.next(); outer.return(); return "returned at a yield" });
function fail() { throw new Error("fail") }

// What `new` leaves does not reach other calls.
function Holder() { this.text = String(1) + typeof Number("2"); this.seen = probeNew(); }
function probeNew() { return typeof new.target }
const held = new Holder();
console.log(held.text, held.seen, typeof String(5), probeNew());

// BigInt.
const big = 2n ** 64n, neg = -7n;
out('bigint', String(big * big), String(big / 3n), String(neg % 3n), String(neg / 2n), String(-neg), String(~neg), typeof big, !0n, !!1n);
out('bigint bits', String(1n << 70n), String(big >> 60n), String((-1n) >> 5n), String(big & 0xffn), String(neg | 6n), String(neg ^ 6n));
let counter = 10n; counter++; --counter; counter += 5n; counter *= 3n; counter -= 1n;
out('bigint updates', String(counter), counter === 44n, counter == 44, counter == '44', 1n < 2, 2n > 1.5, 3n <= '3', 0n == false);
out('bigint text', (255n).toString(16), `${big}`, big + 'x', String(BigInt('  -0 ')), String(BigInt('0x10')), String(BigInt(1e21)), Number(big), String(BigInt.asIntN(8, 255n)), String(BigInt.asUintN(8, -1n)), [3n, 1n, 2n].sort().join());
const errors = (f) => { try { f(); return 'no' } catch (e) { return e.constructor.name } };
out('bigint errors', errors(() => 1n + 1), errors(() => 1n / 0n), errors(() => +1n), errors(() => BigInt(1.5)), errors(() => BigInt('x')), errors(() => JSON.stringify({ a: 1n })), errors(() => 1n >>> 1n), errors(() => new BigInt(1)), errors(() => Math.max(1n)));
const map = new Map([[10n, 'ten']]);
out('bigint keys', map.get(10n), [1n, 2n].includes(2n), Object(1n) instanceof BigInt, typeof Object(1n));
let n = 3; n++; n -= 1; let f = 1.5; f **= 2;
out('numbers still', n, f, -n, ~n, n * n, n - '1', '6' / '2');

// Buffers, views and typed arrays.
const buf = new ArrayBuffer(12), u8 = new Uint8Array(buf), u16 = new Uint16Array(buf, 2, 3), dv = new DataView(buf);
u16[0] = 0x0102; dv.setUint32(4, 0xdeadbeef); dv.setInt16(8, -2, true); u8[11] = 300;
out('buffer', Array.from(u8), u16.length, u16.byteOffset, u16.byteLength, buf.byteLength, dv.getUint32(4, true).toString(16), dv.getInt16(8, true), u16.buffer === buf);
const floats = Float32Array.from([3.5, -1, 2], x => x * 2);
out('typed', Array.from(floats), Array.from(floats.sort()), floats.map(x => x + 1).join(), Array.from(new Int8Array([200, -200, 1])), floats instanceof Float32Array, floats instanceof Uint8Array, Object.prototype.toString.call(floats), Uint32Array.BYTES_PER_ELEMENT);
const sub = u8.subarray(2, 5); sub.fill(9);
out('subarray', Array.from(u8.slice(0, 6)), sub.length, Array.from(new Uint8ClampedArray([-5, 1.5, 2.5, 999])), JSON.stringify(new Uint8Array([1, 2])), Object.keys(sub), [...sub.entries()].length, sub.reduce((a, b) => a + b, 0), sub.indexOf(9), ArrayBuffer.isView(sub), ArrayBuffer.isView(buf));
class Bytes extends Uint8Array { sum() { return this.reduce((a, b) => a + b, 0); } }
out('typed class', new Bytes([1, 2, 3]).sum(), new Bytes(2) instanceof Uint8Array);
const big64 = new BigInt64Array([1n, -1n]); dv.setBigUint64(0, 2n ** 63n);
out('big arrays', String(big64[1]), String(dv.getBigInt64(0)), errors(() => dv.getUint32(10)), errors(() => new Uint16Array(buf, 1)), errors(() => Uint8Array(1)));

// Holes of arrays.
const holey = [1, , 3, , undefined];
let seen = 0; holey.forEach(() => seen++);
out('holes', seen, holey.findIndex((x) => x === undefined), holey.reduce((a, b) => a + ',' + b), holey.reduceRight((a, b) => a + ',' + b), [[1, , 2], , [3]].flat(), Object.keys(holey.concat([, 4])), Object.keys([...holey].sort()).length, Object.keys(holey.slice().sort()), 1 in holey, holey.length, Object.keys(holey.map((x) => x)));
out('array copies', [1, 2, 3].toReversed(), [1, 2, 3].toSpliced(1, 1, 'a', 'b'), [1, 2, 3].with(-1, 0), [1, 2, 3, 4, 5].copyWithin(0, 3));

// Dates: what does not depend on the zone of the machine.
const d = new Date(2024, 1, 28, 13, 45, 30, 250);
out('date parts', d.getFullYear(), d.getMonth(), d.getDate(), d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds(), d.getDay(), new Date(d.getTime()).getHours());
d.setDate(d.getDate() + 2); d.setHours(25);
out('date set', d.getMonth(), d.getDate(), d.getHours(), d.toDateString(), Date.UTC(2024, 0, 1), new Date(0).toISOString(), new Date(-1e14).toISOString(), String(new Date(NaN)), new Date(NaN).getTime());
out('date text', Date.parse('2024-03-07'), Date.parse('2024-03-07T10:00:00Z'), Date.parse('2024-03-07T10:00:00.5+02:30'), Date.parse('Thu, 07 Mar 2024 10:00:00 GMT'), Date.parse('7 March 2024 10:00 GMT+0200'), Date.parse('not a date'), Date.parse('2024-03-07T10:00') === new Date(2024, 2, 7, 10).getTime(), Date.parse('March 7, 2024') === new Date(2024, 2, 7).getTime(), Date.parse(d.toString()) === Math.floor(d / 1000) * 1000, Date.parse(d.toUTCString()) === Math.floor(d / 1000) * 1000);
out('date prim', typeof (d + 1), typeof (d - 1), d < new Date(), JSON.stringify({ d: new Date(0) }), errors(() => new Date(NaN).toISOString()), new Date(2024, 0).getMonth(), new Date(99, 0).getFullYear());
out('normalize', 'é'.normalize('NFD').length, 'é'.normalize().length, '①'.normalize('NFKC'), 'abc'.normalize('NFD'), errors(() => 'a'.normalize('x')));

// Classes: `this` before `super`, `super` in static parts, `new` of a bound.
class Parent { static x = 2; static who() { return 'parent'; } constructor(a, b) { this.sum = a + b; } }
class Early extends Parent { constructor() { try { this.x = 1; } catch (e) { out('before super', e.constructor.name); } super(1, 2); } }
class Never extends Parent { constructor() {} }
class Statics extends Parent { static get x() { return super.x + 1; } static who() { return 'child of ' + super.who(); } }
new Early();
const Half = Parent.bind(null, 10), half = new Half(5);
out('class corners', errors(() => new Never()), Statics.x, Statics.who(), half.sum, half instanceof Parent, half instanceof Half, Half.name, Half.length);

// Iterator helpers and set methods.
function* upto(n) { for (let i = 0; i < n; i++) yield i; }
out('helpers', upto(10).filter((x) => x % 2).map((x) => x * 10).take(3).toArray(), upto(5).drop(3).toArray(), upto(3).flatMap((x) => [x, x]).toArray(), upto(5).reduce((a, b) => a + b), upto(5).some((x) => x > 3), upto(5).every((x) => x > 3), upto(5).find((x) => x > 1), [1, 2].values().map((x) => x + 1).toArray(), Iterator.from([4, 5]).toArray(), Array.from(new Set([1, 2]).union(new Set([2, 3]))), Array.from(new Set([1, 2]).intersection(new Set([2]))), Array.from(new Set([1, 2]).symmetricDifference(new Set([2, 3]))), new Set([1]).isSubsetOf(new Set([1, 2])));
{ const log = []; const g = (function* () { try { yield 1; yield 2; } finally { log.push('closed'); } })(); for (const x of g.map((v) => v)) break; out('helper closes', log); }
out('newer', Object.groupBy([1, 2, 3], (x) => x % 2 ? 'odd' : 'even'), [...Map.groupBy([1, 2, 3], (x) => x > 1).values()], Math.clz32(1), Math.fround(5.5), (123.456).toPrecision(4), (0.000001234).toPrecision(2), (12345).toExponential(2), 'abc'.substr(-2), 'a\uD800'.isWellFormed(), /a.b/gi.source, /a.b/gi.flags, /x/y.sticky, Symbol.keyFor(Symbol.for('k')), Object.isSealed(Object.seal({ a: 1 })), Object.getPrototypeOf(Int8Array).name, errors(() => Boolean.prototype.valueOf.call({})));
(async () => { out('any', await Promise.any([Promise.reject(1), Promise.resolve(2)]), await Promise.any([Promise.reject(1)]).catch((e) => e.constructor.name + e.errors)); })();

// Array methods on what is only like an array, and frozen arrays.
const like = { 0: 'b', 1: 'a', length: 2 };
Array.prototype.push.call(like, 'c'); Array.prototype.sort.call(like); Array.prototype.splice.call(like, 0, 1);
out('array like', like, errors(() => Object.freeze([1]).push(2)));
const fixed = 1; const reassign = () => { fixed = 2; };
out('constants', errors(reassign), errors(() => { const c = 0; c++; }), errors(() => { for (const x of [1]) x += 1; }), errors(() => { const [a] = [1]; [a] = [2]; }), fixed);
function named(a, b) {}
const desc = Object.getOwnPropertyDescriptor(named, 'name');
delete named.name; Object.defineProperty(named, 'length', { value: 7 });
out('function props', desc, named.name, named.length, errors(() => { (() => 0).length = 1; }), Reflect.defineProperty(Object.freeze({}), 'a', { value: 1 }), errors(() => Reflect.construct(function () {}, [], () => 0)), String.fromCodePoint(0xd800).length, errors(() => { [].length = -1; }));
