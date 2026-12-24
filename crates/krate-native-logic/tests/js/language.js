// What the language does, printed. Node and the compiled module must agree.
// The annotated expressions deliberately exercise language edge cases.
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
  // oxlint-disable-next-line eslint/no-unsafe-finally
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
      // oxlint-disable-next-line eslint/default-case-last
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
  // oxlint-disable-next-line eslint/prefer-const
  let a = null, b = 0, c = 'x', d = { n: 1 };
  a ??= 5; b ||= 6; c &&= 'y'; d.n += 2; d.n **= 2; d['n']++; --d.n;
  out('assignments', a, b, c, d, d.n++, d.n, -d.n, +'3', ~5, 7 % 3, -7 % 3, 2 ** 10, 1 << 31, -1 >>> 28, 5 & 3 | 8 ^ 1);
  // oxlint-disable-next-line eslint/radix
  out('numbers', 0.1 + 0.2, 1e21, 1e-7, 123456789012345680000, 1 / 3, -0, 5e-324, (25).toString(2), (0.5).toFixed(0), (1.005).toFixed(2), (1234.5678).toFixed(1), Number(''), Number('0x1f'), Number('1x'), parseInt('12px'), parseFloat('3.14abc'));
  // oxlint-disable-next-line eslint/no-self-compare, eslint/use-isnan, eslint/yoda
  out('equality', null == undefined, null == 0, '1' == 1, NaN === NaN, Object.is(NaN, NaN), Object.is(0, -0), [1] == 1, 'b' > 'a', '10' < '9', 10 < 9, null >= 0, undefined >= 0);
  out('strings', 'a' + 1 + 2, 1 + 2 + 'a', `t${1 + 1}${null}${[1, [2, 3]]}`, [] + {}, 'x' + undefined);
  // oxlint-disable-next-line eslint/symbol-description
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
  // oxlint-disable-next-line eslint/object-shorthand
  const self = { v: 3, f() { return [1].map(() => this.v); }, g: function () { return this === undefined; } };
  const g = self.g;
  out('this', self.f(), g(), g.call(1), g.bind(undefined)());
  function Old(x) { this.x = x; }
  Old.prototype.get = function () { return this.x; };
  out('constructor function', new Old(4).get(), new Old(1) instanceof Old);
}

// Variables before their declarations.
function early(f) { try { return f() } catch (e) { return e.constructor.name } }
// oxlint-disable-next-line eslint/prefer-const
console.log(early(() => { x; let x = 1 }), early(() => { const f = () => y; const r = f(); const y = 2; return r }));
console.log(early(() => { const c = c + 1 }), early(() => { new K(); class K {} }), early(() => { hoisted(); let z; function hoisted() { return z } }));
// oxlint-disable-next-line eslint/prefer-const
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
// oxlint-disable-next-line unicorn/no-accessor-recursion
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
// oxlint-disable-next-line eslint/no-extra-label
closes((l) => { outer: for (const x of source(l, 1)) continue outer; return "own label" });
closes((l) => { outer: for (const y of [1, 2]) for (const x of source(l)) continue outer; return "outer label" });
// oxlint-disable-next-line eslint/no-extra-label
closes((l) => { done: for (const x of source(l)) { try { break done } finally { l.push("finally") } } return "through finally" });
closes((l) => { for (const x of source(l)) { try { throw 1 } catch { break } } return "caught" });
closes((l) => { const [a] = source(l); return "first " + a });
closes((l) => { const [a, b, c, d] = source(l); return "past the end " + d });
// oxlint-disable-next-line eslint/prefer-const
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
out('bigint bits', String(1n << 70n), String(big >> 60n), String((-1n) >> 5n), String(big & 0xFFn), String(neg | 6n), String(neg ^ 6n));
let counter = 10n; counter++; --counter; counter += 5n; counter *= 3n; counter -= 1n;
out('bigint updates', String(counter), counter === 44n, counter == 44, counter == '44', 1n < 2, 2n > 1.5, 3n <= '3', 0n == false);
// oxlint-disable-next-line unicorn/prefer-bigint-literals
out('bigint text', (255n).toString(16), `${big}`, big + 'x', String(BigInt('  -0 ')), String(BigInt('0x10')), String(BigInt(1e21)), Number(big), String(BigInt.asIntN(8, 255n)), String(BigInt.asUintN(8, -1n)), [3n, 1n, 2n].sort().join());
const errors = (f) => { try { f(); return 'no' } catch (e) { return e.constructor.name } };
// oxlint-disable-next-line eslint/no-new-native-nonconstructor
out('bigint errors', errors(() => 1n + 1), errors(() => 1n / 0n), errors(() => +1n), errors(() => BigInt(1.5)), errors(() => BigInt('x')), errors(() => JSON.stringify({ a: 1n })), errors(() => 1n >>> 1n), errors(() => new BigInt(1)), errors(() => Math.max(1n)));
const map = new Map([[10n, 'ten']]);
out('bigint keys', map.get(10n), [1n, 2n].includes(2n), Object(1n) instanceof BigInt, typeof Object(1n));
let n = 3; n++; n -= 1; let f = 1.5; f **= 2;
out('numbers still', n, f, -n, ~n, n * n, n - '1', '6' / '2');

// Buffers, views and typed arrays.
const buf = new ArrayBuffer(12), u8 = new Uint8Array(buf), u16 = new Uint16Array(buf, 2, 3), dv = new DataView(buf);
u16[0] = 0x0102; dv.setUint32(4, 0xDEADBEEF); dv.setInt16(8, -2, true); u8[11] = 300;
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
// oxlint-disable-next-line unicorn/no-confusing-array-with
out('array copies', [1, 2, 3].toReversed(), [1, 2, 3].toSpliced(1, 1, 'a', 'b'), [1, 2, 3].with(-1, 0), [1, 2, 3, 4, 5].copyWithin(0, 3));

// Dates: what does not depend on the zone of the machine.
const d = new Date(2024, 1, 28, 13, 45, 30, 250);
// oxlint-disable-next-line unicorn/consistent-date-clone
out('date parts', d.getFullYear(), d.getMonth(), d.getDate(), d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds(), d.getDay(), new Date(d.getTime()).getHours());
d.setDate(d.getDate() + 2); d.setHours(25);
out('date set', d.getMonth(), d.getDate(), d.getHours(), d.toDateString(), Date.UTC(2024, 0, 1), new Date(0).toISOString(), new Date(-1e14).toISOString(), String(new Date(NaN)), new Date(NaN).getTime());
out('date text', Date.parse('2024-03-07'), Date.parse('2024-03-07T10:00:00Z'), Date.parse('2024-03-07T10:00:00.5+02:30'), Date.parse('Thu, 07 Mar 2024 10:00:00 GMT'), Date.parse('7 March 2024 10:00 GMT+0200'), Date.parse('not a date'), Date.parse('2024-03-07T10:00') === new Date(2024, 2, 7, 10).getTime(), Date.parse('March 7, 2024') === new Date(2024, 2, 7).getTime(), Date.parse(d.toString()) === Math.floor(d / 1000) * 1000, Date.parse(d.toUTCString()) === Math.floor(d / 1000) * 1000);
out('legacy numeric dates', ['0', '1', '12', '13', '31', '32', '49', '50', '99', '100', '001'].map(s => new Date(s).toDateString()).join('|'));
out('date prim', typeof (d + 1), typeof (d - 1), d < new Date(), JSON.stringify({ d: new Date(0) }), errors(() => new Date(NaN).toISOString()), new Date(2024, 0).getMonth(), new Date(99, 0).getFullYear());
out('normalize', 'é'.normalize('NFD').length, 'é'.normalize().length, '①'.normalize('NFKC'), 'abc'.normalize('NFD'), errors(() => 'a'.normalize('x')));

// Classes: `this` before `super`, `super` in static parts, `new` of a bound.
class Parent { static x = 2; static who() { return 'parent'; } constructor(a, b) { this.sum = a + b; } }
// oxlint-disable-next-line eslint/no-this-before-super
class Early extends Parent { constructor() { try { this.x = 1; } catch (e) { out('before super', e.constructor.name); } super(1, 2); } }
// oxlint-disable-next-line eslint/constructor-super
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
// oxlint-disable-next-line unicorn/no-single-promise-in-promise-methods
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
out('function props', desc, named.name, named.length, errors(() => { (() => 0).length = 1; }), Reflect.defineProperty(Object.freeze({}), 'a', { value: 1 }), errors(() => Reflect.construct(function () {}, [], () => 0)), String.fromCodePoint(0xD800).length, errors(() => { [].length = -1; }));

// `switch`: texts of one length, texts made while running, numbers, cases that
// run on, a default in the middle, and what is no text.
{
  // oxlint-disable-next-line eslint/no-duplicate-case
  const kind = (v) => { switch (v) { case 'ab': return 1; case 'cd': case 'ef': return 2; case '': return 3; case 'abc': return 4; case 'ab': return 5; default: return 0; } };
  const letters = ['a', 'b', 'c', 'd', 'e', 'f'];
  // oxlint-disable-next-line eslint/no-new-wrappers
  out('switch texts', ['ab', letters[0] + letters[1], letters[2] + letters[3], 'ef', '', 'abc', 'a' + 'bc'.slice(0, 2), 'abd', 'x', 'é', 'aé', null, undefined, 1, ['ab'], new String('ab')].map(kind));
  { let grown = ''; const seen = []; for (const l of letters.slice(0, 4)) { grown += l; seen.push(kind(grown)); } out('switch grown', seen); }
  const count = (v) => { switch (v) { case 0: return 'zero'; case 1: return 'one'; case -1: return 'less'; case 7: case 8: return 'some'; case 2147483647: return 'most'; } return 'none'; };
  out('switch numbers', [0, -0, 1, -1, 7, 8, 9, 0.5, NaN, Infinity, 2147483647, 2147483648, -2147483648, '1', true, null].map(count));
  // oxlint-disable-next-line eslint/default-case-last
  const runs = (v) => { const l = []; switch (v) { case 'a': l.push('a'); default: l.push('rest'); case 'b': l.push('b'); break; case 'c': { l.push('c'); } case 'd': if (v === 'd') { l.push('d'); break; } else l.push('not d'); case 'e': l.push('e'); } return l; };
  out('switch runs on', ['a', 'b', 'c', 'd', 'e', 'z'].map(runs));
  const ends = (v) => { const l = []; for (let i = 0; i < 3; i++) { switch (v) { case 'next': l.push(i); continue; case 'stop': l.push('stop'); break; case 'both': if (i) { l.push('if'); break; } else { l.push('else'); continue; } default: l.push('other'); } l.push('after'); } return l; };
  out('switch leaves', ['next', 'stop', 'both', '?'].map(ends));
  { const one = 'one'; const mixed = (v) => { switch (v) { case one: return 1; case 2: return 2; case 'three': return 3; case null: return 4; case (() => 'five')(): return 5; } }; out('switch mixed', ['one', 2, 'three', null, 'five', undefined, 6].map(mixed)); }
  // oxlint-disable-next-line eslint/yoda
  out('text or not', letters.map((l) => l === 'c'), 'é' === letters[0], letters[0] + 'é' === 'aé', Object.keys({ abc: 1 })[0] === 'abc', Object.keys({ abc: 1 })[0] === 'abd', ['ab', 'cd'].map((k) => ({ [k]: 1 }, k === 'ab')));
}

// Functions with captures that are called by name: another value tardy, not a
// function yet, one instance for each round, without end, with `this`.
{
  let step = 1;
  function add(a, b) { return a + (b ?? step); }
  const twice = (a) => add(add(a));
  out('by name', add(1), twice(1), add(1, 5), add(...[1, 2]), (step = 3, twice(1)));
  var tardy; out('not yet', errors(() => tardy(1))); tardy = (x) => x + step; out('late', tardy(1)); tardy = null; out('gone', errors(() => tardy(1)));
  let changed = (x) => x + step; const use = (x) => changed(x); const before = use(1); changed = (x) => x * 100 + step; out('changed', before, use(1));
  const rounds = []; for (let i = 0; i < 3; i++) { function at(x) { return x ? at(x - 1) + i : i; } rounds.push(at(2)); } out('rounds', rounds);
  let depth = 0; function endless(x) { depth++; return endless(x + step) + 1; } out('endless', errors(() => endless(0)), depth > 100);
  function which() { return this === undefined; } const keep = () => which() && step; out('this by name', keep());
  function counted() { return arguments.length + step; } const c = () => counted(1, 2, 3); out('arguments by name', c());
  function made() { return new.target === undefined && step > 0; } const m = () => made(); out('target by name', m());
  function* some(n) { for (let i = 0; i < n; i++) yield i + step; } const all = () => [...some(3)]; out('generator by name', all());
  out('early by name', errors(() => soon(1))); const soon = (x) => x + step; const again = () => soon(1); out('soon', again());
}

// Generators in loops and in each other, with and without the usual `next`.
{
  function* inner(n) { const got = yield n; return got ? 'got ' + got : 'end'; }
  function* outer() { const a = yield* inner(1); const b = yield* inner(2); return [a, b]; }
  const g = outer(); out('delegate', g.next(), g.next('x'), g.next(), g.next(), g.next());
  const thrown = outer(); thrown.next(); out('delegate throws', errors(() => thrown.throw(new RangeError('r'))), thrown.next());
  const log = []; const own = { [Symbol.iterator]() { return { i: 0, next(...a) { log.push(a.length); return { get done() { log.push('done'); return this.i > 1; }, i: this.i, value: this.i++ }; } }; } };
  function* through() { yield* own; } out('own iterator', [...through()], log.filter((l) => l !== 'done'), (() => { log.length = 0; const l = []; for (const x of own) l.push(x); return l; })(), log);
  function* patched() { yield 1; yield 2; } const p = patched(); p.next = function () { return { done: true, value: 9 }; }; out('own next', [...p]);
  function* bad() { yield* { [Symbol.iterator]: () => ({ next: () => 1 }) }; } out('no object', errors(() => [...bad()]));
  const self = (function* () { yield* self; })(); out('itself', errors(() => self.next()));
  class Tree { constructor(k, l, r) { this.k = k; this.l = l; this.r = r; } *[Symbol.iterator]() { if (this.l) yield* this.l; yield this.k; if (this.r) yield* this.r; } }
  out('tree', [...new Tree(2, new Tree(1), new Tree(4, new Tree(3)))]);
}
// oxlint-disable-next-line eslint/no-loss-of-precision
out('low bits', [2147483648, 4294967301.5, -4294967301, 9007199254740993, 9223372036854775807, 1e19, -1e19, 1e300, NaN, -Infinity].map((n) => [n | 0, n >>> 0, n << 3, ~n]));
{
  // Replacements: every form of `$`, functions, what is not ASCII.
  const s = 'a-b--c 2024-03-07';
  out('replace', s.replace('-', '+'), s.replaceAll('-', '+'), s.replace(/-/g, ''), s.replace(/x/g, 'y') === s, s.replace(/(\d+)-(\d+)-(\d+)/, '$3.$2.$1 $& $$ $4 $0 $10 $01 [$`|$\']'), s.replace('b', '<$&$1$$>'), s.replaceAll('', '.'), s.replace(/(?:)/g, '.'), 'abc'.replace(/$/, '!'), 'aaa'.replace(/a/y, 'b'), 'x'.replace(/(y)?x/, '[$1]'));
  out('replace named', s.replace(/(?<y>\d+)-(?<m>\d+)/, '$<m>/$<y>$<none>$<'), s.replace(/(\d+)/, '$<y>'), s.replace(/(?<y>\d+)/, (...a) => JSON.stringify(a)));
  const calls = []; out('replace by', s.replace(/([a-c])(-)?/g, (...a) => { calls.push(a.length, a[2] ?? 'none', a.at(-2)); return a[1].toUpperCase(); }), calls, 'abc'.replace('b', (m, i, all) => m + i + all), 'abc'.replace(/b/, () => undefined), 'abc'.replace(/b/, { toString: () => '$&$&' }));
  out('replace wide', 'aé-é'.replace(/é/g, 'e'), 'abc'.replace(/b/, 'é$&'), 'abc'.replace('é', 'x'), 'a\u{1F600}b'.replace(/(?:)/gu, '.').length, 'abc'.replace(/b/, () => 'é') + 'x');
  const r = /a/g; r.lastIndex = 2; out('last index', 'aaa'.replace(r, 'b'), r.lastIndex, /b/.exec('abc').index, Object.keys(/(b)(?<c>c)?/.exec('abc')), /(b)(?<c>c)?/.exec('abd').groups.c === undefined);
  const short = 'x'.repeat(21), parts = []; for (let i = 0; i < 4; i++) parts.push((short + 'y'.repeat(i)).length, short + 'y'.repeat(i) + i === 'x'.repeat(21) + 'y'.repeat(i) + i); out('short texts', parts, ('' + 1234567890 + 'abcdefghijkl').length, 'abcdefgh'.slice(1, 7) + 12, ('ab' + 'é').length);
}
{
  const n = Array.from({ length: 100 }, (_, i) => (i * 37) % 101), pairs = n.map((x, i) => ({ k: x % 5, i }));
  out('sort', [...n].sort((a, b) => a - b).join() === Array.from(n).sort((a, b) => (a < b ? -1 : 1)).join(), [...n].sort().slice(0, 12), pairs.sort((a, b) => b.k - a.k).map((p) => p.i).join());
  out('sort odd', [3, undefined, 1, , 2].sort((a, b) => b - a), [3, undefined, 1, , 'b', null, 'a'].sort().length, [undefined, 2, undefined, 1].sort(), errors(() => [2, 1].sort(() => { throw new RangeError('x'); })), [3, 1, 2].sort(() => NaN), [2, 1].sort((a, b) => a > b), ['é', 'z', 'a', 'Z'].sort());
}

// Variables that look as if they always held a number, a boolean or a text.
{
  const t = (v) => typeof v;
  function before() { const a = [t(x), t(y)]; var x = 1; for (var y = 0; y < 2; y++); return [...a, t(x), t(y)]; }
  function perhaps(c) { if (c) { var x = 1; } if (c && (y = 2)); var y; const z = c ? 1 : undefined; return [t(x), t(y), t(z)]; }
  function rounds() { const l = []; for (let i = 0; i < 2; i++) { let x; if (i) x = i; l.push(t(x)); x = 5; } return l; }
  function hoisted() { const a = t(get()); var x = 1; function get() { return x; } return [a, t(get())]; }
  function left(o) { let x = 1; try { o.p.q; x = 2; } catch { x = 'e'; } finally { x += 1; } out: { if (x) break out; var w = 1; } return [x, t(w)]; }
  function cases(v) { switch (v) { case 1: var x = 1; case 2: return t(x); } }
  function big(a, b) { let n = a * b; n -= a; n++; return typeof n; }
  function missing(a, b) { return [t(a), t(b)]; }
  function sum(n, by) { let s = 0; for (let i = 0; i < n; i++) s += i * by; return s; }
  function deep(n) { return n > 0 ? deep(n - 1) + 1 : 0; }
  function falls(n) { if (n > 1) return n; }
  // oxlint-disable-next-line eslint/no-else-return
  function sign(n) { if (n < 0) return '-'; else return n ? '+' : ''; }
  let count = 0, on = false, text = ''; const step = () => { count += 2; on = !on; text += count; return count; };
  function given(a) { a ||= 3; return a; }
  function* turns(n) { let x = n; x = yield x; return t(x); }
  const gen = turns(1); gen.next();
  let swap = 1, other = 'o'; [swap, other] = [other, swap];
  // oxlint-disable-next-line eslint/prefer-const
  let each = 0; for (each of ['e']); let half; const reads = () => t(half); const early = reads(); half = 1;
  out('kinds', before(), perhaps(true), perhaps(false), rounds(), hoisted(), left({}), cases(1), cases(2), big(2, 3), big(2n, 3n), missing(1), missing(1, 2), sum(4, 2.5), deep(5), t(falls(1)), falls(2), sign(-1), sign(0) === '', sign(3));
  out('kinds later', step(), step(), count, on, text, given(0), given(''), gen.next('x').value, t(swap), t(other), t(each), early, reads(), true + 1, 1 + 'a', -'3', ~'3', +true);
  let i = 0; const l = [i++, i++, ++i, i--, i]; i += 'x'; out('kinds changed', l, i, i++, i); let z = -0; out('kinds zero', 1 / z, 1 / (z + 0), z++, 1 / -z);
  function self(a) { return a; } const other2 = [self][0]; out('kinds as value', t(self(1)), t(other2('s'))); class K { static v = count + 1; f = count; } out('kinds in classes', K.v, new K().f);
}
{
  // A name with one function, and other things it is given.
  const n = 1; const f0 = (x) => x + n, g0 = (x) => x - n; const l = [];
  for (const f of [f0, g0]) { const h = () => f(5); l.push(h()); }
  for (var v = f0; l.length < 3; v = g0) l.push(v(10)); l.push(v(10));
  const [p] = [g0]; const q = () => p(1); let r = g0; const s = () => r(1); l.push(q(), s()); r = (x) => x * 10 + n; l.push(s());
  function own(a) { const inner = () => a(3); a = (x) => x + n; return inner(); } l.push(own());
  function passed(a) { const inner = () => a(3); const first = inner(); a = (x) => x + n; return [first, inner()]; } l.push(passed(g0));
  try { throw f0; } catch (e) { const c = () => e(7); l.push(c()); }
  var late1 = function (x) { return x + n; }; const use1 = () => late1(1); l.push(use1());
  out('one function', l, errors(() => { const u = () => w(1); u(); var w = () => n; }));
}
{
  // Objects whose properties outgrow the room they were made with.
  class Grows { constructor(n) { for (let i = 0; i < n; i++) this['p' + i] = i; } }
  const all = (o) => Object.entries(o).map(([k, v]) => k + v).join();
  const some = [1, 3, 4, 9, 2, 30, 60, 5].map((n) => new Grows(n)); out('objects that grow', some.map(all));
  class Child extends Grows { a = 'a'; constructor() { super(5); this.z = this.a + this.p4; } } out('and their children', all(new Child()), all(new Child()));
  const f = function named(a, b) { return n; }; const n = 7; for (let i = 0; i < 12; i++) f['k' + i] = i; f.k3 = -0;
  out('functions with properties', f(), Object.keys(f).length, 1 / f.k3, f.name, f.length, Object.getOwnPropertyNames(f).slice(0, 3));
  // oxlint-disable-next-line eslint/object-shorthand
  const key = 'computed'; const m = { [key]() { return 1; }, [key + 2]: function () {}, get [key + 3]() { return 3; }, [Symbol('s')]: () => 1 };
  out('names known late', m.computed.name, m.computed2.name, m.computed3, Object.getOwnPropertyNames(m.computed), Object.getOwnPropertySymbols(m).map((s) => m[s].name));
  const many = []; for (let i = 0; i < 40; i++) many.push(i); const spread = Math.max.bind(null, ...many); out('many bound', spread(3), spread(99), spread.name, spread.length);
  const [v0, v1, v2, v3, v4, v5, v6, v7, v8, v9] = many; const v = many.map((x) => x * 2);
  const wide = () => [v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v, n, f(), all].length + v9 + v[39]; out('many captured', wide());
  // Copies are made with room for what is written behind them.
  const base = { a: 1, b: { c: 2 }, 3: 'three', [Symbol.iterator]: undefined, get g() { return this.a; } };
  const copy = { ...base, d: 4, a: 0, e: 5, f: 6, h: 7 }; copy.b.c = 9; out('copies with more', all(copy), copy.g, base.b.c, Symbol.iterator in copy);
  const { a, d, ...others } = copy; others.x = 1; others.y = 2; others.w = 3; out('what is left', a, d, all(others), Object.keys(copy).length);
  out('copies of others', { ...'hey', z: 1 }, { ...null, z: 1 }, { ...[1, 2], z: 1 }, { ...undefined }, { ...5, y: 2 }, errors(() => ({ ...{ get x() { throw new Error('read'); } } })));
}
{
  // Arrays: those of a literal are kept in the object until they grow.
  const l = [1, 'b']; for (let i = 0; i < 9; i++) l.push(i); l[1] = l; l[1] = -0; out('arrays that grow', l, l.length, 1 / l[1]);
  const s = [1, 2, 3]; s.length = 1; s.push('x'); s[5] = 5; out('longer and shorter', s, 3 in s, s.indexOf(undefined), s.includes(undefined), s.pop(), s.pop(), s.length);
  const t2 = [3, 1, 2]; const same = t2; t2.sort(); t2.reverse(); t2.splice(1, 1, 'a', 'b', 'c', 'd', 'e', 'f'); out('changed in place', same, same === t2, t2.shift(), t2.unshift(8, 9), t2);
  const o = { x: 1 }, y = Symbol('y'); const mixed = [NaN, 0, '1', 1, null, undefined, true, o, y, 10n, 'text' + 1, -Infinity];
  out('searches', mixed.indexOf(NaN), mixed.includes(NaN), mixed.indexOf(-0), mixed.includes(-0), mixed.indexOf('1'), mixed.indexOf(1), mixed.indexOf(null), mixed.lastIndexOf(undefined), mixed.indexOf(true), mixed.indexOf(o), mixed.indexOf({ x: 1 }), mixed.includes(y), mixed.indexOf(10n), mixed.indexOf('text1'), mixed.indexOf(-Infinity), [, 1].includes(null), [1, 2, 1].indexOf(1, 1), [1].indexOf(1, 5));
  // oxlint-disable-next-line unicorn/no-zero-fractions
  const at = [1, 2, 3]; out('places', at[-0], at[1.5], at[-1], at['1'], at[4294967296], at[2 ** 31], at[NaN], ((at[-1] = 'm'), at.length), at[-1], ((at[3.0] = 4), at.length), errors(() => { 'use strict'; Object.freeze(at)[0] = 9; }), at[0]);
  // oxlint-disable-next-line eslint/no-self-assign
  let p = 1, q = 2, r = 3; [p, q] = [q, p]; [p, q, r] = [r, p]; [r = 'd', q] = [, q]; out('exchanged', p, q, r);
  // oxlint-disable-next-line eslint/prefer-const
  const h = [5, 6, 7]; let i = 0; [h[i++], h[i++]] = [h[i], h[i + 1], i++]; out('in order', h, i); let whole = [h[0], h[1]] = [h[1], h[0], 3]; out('used as a value', whole, h);
  // oxlint-disable-next-line eslint/no-self-compare
  const nan = new Float64Array(1); new Uint32Array(nan.buffer)[1] = 0xFFF90000; const kept = [nan[0], -nan[0]]; out('every NaN', kept, { n: nan[0] }.n, typeof kept[0], kept[0] === kept[0], [0 / 0, -(0 / 0), Math.sqrt(-1)]);
  out('extremes', [Number.MAX_VALUE, -Number.MAX_VALUE, 5e-324, -5e-324, -0].map((x) => [x, 1 / x]), [2 ** 53, -(2 ** 63), 1e308 * 10, -1e308 * 10]);
}
{
  // Reads and writes one after the other, which are done at once while the objects have the shapes seen before.
  class Fiber { constructor(tag, key, mode) { this.tag = tag; this.key = key; this.a = this.b = this.c = null; this.n = 0; this.list = []; this.more = { tag, deep: [mode] }; this.mode = mode; this.get = () => this.tag; } }
  const made = []; for (let i = 0; i < 4; i++) made.push(new Fiber(i, 'k' + i, -1)); made[1].list.push(1);
  out('made alike', made, made[0].list === made[2].list, made.map((f) => f.get()), Object.keys(made[3]));
  const copy = (to, from) => { to.tag = from.tag; to.b = to.c = from.key; from.a = to; to.list = from.list; to.n = 7; return (to.mode = from.n), (to.extra = undefined), (from.last = 1), to; };
  for (let i = 0; i < 3; i++) { const t = copy(new Fiber(9), made[i]); out('copied', t.tag, t.b, t.c, t.mode, 'extra' in t, t.list === made[i].list, made[i].a === t, Object.keys(made[i])); }
  const self = new Fiber(1, 'self'); copy(self, self); out('from itself', self.a === self, self.b, self.mode, self.last, 'extra' in self);
  const log = []; const odd = { get tag() { log.push('get tag'); return 'T'; }, get key() { log.push('get key'); return log.length; }, set a(v) { log.push('set a'); }, list: 1, n: 2, set last(v) { log.push('last ' + v); } };
  for (let i = 0; i < 3; i++) { const t = copy(new Fiber(9), odd); out('accessors', t.tag, t.b, t.mode, log.splice(0)); }
  const p = new Proxy(new Fiber(5, 'p'), { get(t, k) { log.push('get ' + String(k)); return t[k]; }, set(t, k, v) { log.push('set ' + String(k)); t[k] = v; return true; } }); copy(p, p); out('a proxy', log.splice(0));
  const fill = (o) => { o.x = 1; o.y = 2; o.z = 3; return o; };
  out('added', [{}, {}, { x: 0 }, { z: 0 }, [], () => 1, Object.create({ y: 5 }), Object.create(null)].map((o) => Object.keys(fill(o))));
  for (const o of [Object.freeze({ x: 0, y: 0, z: 0 }), Object.freeze({}), Object.preventExtensions({ x: 0 }), null, undefined]) out('stops', errors(() => fill(o)), o);
  class Base {} class Sub extends Base { constructor() { super(); this.x = 'x'; this.y = 'y'; } } const s1 = new Sub(); new Sub();
  Object.defineProperty(Base.prototype, 'y', { set(v) { log.push('caught ' + v); }, configurable: true }); const s2 = new Sub();
  Object.defineProperty(Base.prototype, 'y', { value: 1, writable: false, configurable: true }); out('a prototype that changes', Object.keys(s1), Object.keys(s2), log.splice(0), errors(() => new Sub()));
  delete Base.prototype.y; out('and back', Object.keys(new Sub()));
  let shared = 1; const setter = { set x(v) { shared = v; } }; const order = (o) => { o.x = 5; o.y = shared; return o.y; }; out('what a setter changes', order(setter), order({}), order(setter));
  const take = ({ id, kind = 'none', on = null, id: again, n = 4 }) => [id, kind, on, again, n];
  out('taken', take({ id: 1 }), take({ id: 2 }), take({ id: 3, kind: 'k', n: null }), take({ kind: undefined, on: 0 }), take(Object.create({ id: 'up', n: 1 })), take([]), take('text'), take(5));
  Object.prototype.kind = 'everywhere'; out('taken later', take({ id: 1 })); delete Object.prototype.kind; out('taken again', take({ id: 1 }), errors(() => take(null)), errors(() => take(undefined)));
  const rest = (v) => { const { a, b = 2, ...others } = v; return [a, b, others]; }; out('and the others', rest({ a: 1, c: 3 }), rest({ a: 1, c: 3 }), rest({ b: 5 }));
  // oxlint-disable-next-line eslint/getter-return
  const wide = ({ a, b = 'b', c, d = null, e, f = 6, g, h = [] }) => [a, b, c, d, e, f, g, h]; for (const v of [{ a: 1, c: 3 }, { a: 2, c: 4 }, { a: 1, b: undefined, h: 0 }, Object.create({ g: 'up' }), [], 'text', 5, { get c() { log.push('c'); return 1; }, get g() { log.push('g'); } }]) out('many taken', wide(v), log.splice(0)); Object.prototype.g = 'all'; out('many taken later', wide({ a: 1, c: 3 })); delete Object.prototype.g; out('and again', wide({ a: 1, c: 3 }), errors(() => wide(null)));
  const lazy = { get a() { log.push('a'); return undefined; }, get b() { log.push('b'); return 1; } }; { let calls = 0; const two = (o) => { const { a = ++calls, b } = o; return [a, b, calls]; }; out('defaults in order', two(lazy), two(lazy), two({ b: 2 }), log.splice(0)); }
  const big = () => { const o = {}; for (let i = 0; i < 60; i++) o['p' + i] = i; o.p1 = 'one'; o.p2 = o.p3; o.q = 'new'; o.r = o.p59; return [o.p1, o.p2, o.q, o.r, Object.keys(o).length]; }; out('a large one', big(), big(), big());
  const inside = (o, v) => { try { o.x = v; o.y = v; if (v === 2) throw v; return o.x; } catch (e) { o.x = 'caught'; o.y = e; return o; } finally { o.z = v; o.at = o.y; } }; for (const v of [1, 2, 3]) { const o = {}; out('in a finally', inside(o, v), o); }
  function Old(a) { this.name = a; this.length = 3; this.at = 0 / 0; } Old.prototype.name = 'proto'; out('functions as classes', new Old('n'), new Old('m').name, [1, 2].map((i) => (Old.name2 = i, Old.name3 = i + 1, Old.name2 + Old.name3)));
}
{
  // Private names: the same places see several classes and shapes.
  const make = (start) => class { #n = start; #list = []; static #made = 0; constructor() { this.#list.push(this.#n); new.target.count?.(); } get n() { return this.#n; } add(k) { this.#n += k; this.#n++; --this.#n; this.#list = [...this.#list, this.#n]; return this.#list.join(); } static make() { this.#made++; return new this(); } static get made() { return this.#made; } #hidden() { return this.#n * 2; } twice() { return this.#hidden(); } has(o) { return #n in o; } swap(o) { [this.#n, o.#n] = [o.#n, this.#n]; } maybe(o) { return o?.#n; } };
  const A = make(1), B = make(100), a = A.make(), a2 = A.make(), b = B.make();
  for (let i = 0; i < 3; i++) out('private names', a.add(i), b.add(i), a2.add(1), a.twice(), b.twice(), a.n, b.n);
  a.swap(a2); out('private and shared', a.n, a2.n, a.has(a2), a.has(b), A.made, B.made, a.maybe(null), a.maybe(a2), Object.keys(a)); a.more = 1; a.other = 2; out('after more properties', a.add(5), a.n, a2.add(5));
}
{
  // `f.call(...)` where `call` is not that of functions, or `f` no function.
  const has = Object.prototype.hasOwnProperty, own = { call: (a, b) => ['own', a, b] }; function self(a) { 'use strict'; return [this, a, arguments.length]; } const bound = self.bind('b');
  const via = (f, a, b) => f.call(a, b); for (let i = 0; i < 3; i++) out('call through', via(has, { x: 1 }, 'x'), via(has, { x: 1 }, 'y'), via(self, i, 'arg'), via(own, 1, 2), via(bound, 0, 'x'), errors(() => via({}, 1)), errors(() => via(undefined, 1)), errors(() => via(class {}, 1)));
  self.call = () => 'mine'; out('its own call', via(self, 1, 2));
}
{
  // Every operand is read when its turn comes, whatever a later one does.
  const q = { name: 'q' }; const mk = () => ({ name: 'o' }); let o, k, i, t;
  o = mk(); t = o; o.x = (o = q, 1); out('order member', t.x, q.x);
  o = mk(); t = o; k = (o.y = (o = q, 2)); out('order member value', k, t.y, q.y);
  o = mk(); t = o; k = (o['z'] = (o = q, 3)); out('order index value', k, t.z, q.z);
  o = mk(); t = o; o.next = o = { n: 1 }; out('order next', t.next === o, o.n);
  const chain = (a, b) => a.next = a = b; o = mk(); t = { b: 1 }; out('order chain', chain(o, t) === t, o.next === t, 'next' in t);
  let a = [5, 6, 7, 8]; i = 2; a[--i] = a[i] + 1; out('order key', a, i); a = [1, 2, 3]; i = 0; a[i] = i++; a[i] = (i++, 9); k = (a[i] = i++); out('order key value', a, i, k);
  a = [1, 2, 3]; i = 0; a[i++] += a[i]; a[i] += i++; a[i++] ||= i; out('order compound', a, i); a = [0, 0, 0]; i = 0; a[i++] ||= a[i++] = i; out('order logical', a, i);
  i = 1; out('order sum', i + (i = 5), i * (i = 2) + i, i++ + i, i-- - i, `${i}${i++}${i}`, [i, i++, i], { a: i, b: i++, c: i });
  i = 3; out('order compare', i < (i = 9), i === (i = 1), i == (i = 1), i > (i = 0) || i, (i = 4, i) && i++, i ? i++ : 0, i);
  const f = (...v) => v; i = 0; out('order arguments', f(i, i++, i, (i = 7), i), Math.max(i, (i = 1)), [].concat(i, (i = 2), i));
  let g = (v) => ['g', v]; const g2 = (v) => ['g2', v]; k = g(g = g2); out('order callee', k[0], k[1] === g2); g = (v) => ['g', v]; o = { m: g, name: 'm' }; k = o.m(o.m = g2); out('order method', k[0]); o = { m: (v) => v }; t = o; k = t.m((t = null, 6)); out('order receiver', k);
  o = { get m() { i = 'changed'; return (v) => v; } }; i = 'before'; out('order getter', o.m(i), i);
  o = mk(); i = 1; o.a = i; o.b = i; o.c = (i = 2); o.d = i; o.e = i; o.f = i++; o.g = i; o.h = i; out('order run', o); t = mk(); o.p = t.name; t.name = 'new'; o.q = t.name; o.r = o.q = 'last'; t.back = o.r; t.more = o.p; out('order copies', o.p, o.q, o.r, t);
  class P { #v = 0; #w = 1; set(n) { let self = this; const other = new P(); self.#v = (self = other, n); return [this.#v, other.#v]; } two(n) { let s = this; const other = new P(); const r = s.#w = (s = other, n); return [r, this.#w, other.#w]; } } out('order private', new P().set(4), new P().two(5));
  const { x = i, y = (i = 10), z = i } = {}; out('order defaults', x, y, z); let m = 1, n = 2; [m, n] = [n, m += 1]; out('order exchange', m, n); [a[i = 0], a[i = 1]] = [i, i]; out('order targets', a, i);
  switch (i) { case (i = 5, 1): out('order switch', i); break; default: out('order switch no', i); } o = { a: 1 }; delete (t = o).a; out('order delete', t, o); i = 1; out('order in', (i = 0, i) in [1], i in (i = 5, [1]), typeof (i = 's'), i, void (i = 2), i);
  // oxlint-disable-next-line oxc/misrefactored-assign-op
  i = 0; const lazy = () => (i++, { get v() { return i; } }); out('order calls', lazy().v + lazy().v, lazy().v * i, i); i = 2; out('order power', i ** (i = 3), (i = 2) ** i, -i + (i = 8), !(i = 0) + i); i = 'a'; i += (i = 'b') + i; out('order text', i); i = 1; i += (i = 5); out('order own', i); i = 1; i -= (i = 5, 2) + i; out('order own minus', i);
}
{
  // Found by the fuzzer (tools/fuzz): values that were wrong without an error.
  const kind = (f) => { try { return f(); } catch (e) { return e.constructor.name; } };
  class P { constructor() { this.init(); } }
  class Q extends P { #y = 2; static #t = 5; static t() { return this.#t; }
    init() { this.early = [kind(() => this.#y), kind(() => (this.#y = 3)), kind(() => this.#y++), #y in this]; } }
  class R extends Q {}
  out('private', new Q().early, Q.t(), kind(() => R.t()));
  out('const early', kind(() => { z = 1; const z = 2; }), kind(() => { const z = 2; z = 3; }));
  function* h() { try { yield 'h'; return 'done'; } catch (e) { yield 'caught ' + e; return 'after'; } finally { out('h fin'); } }
  function* g() { try { out('delegated', yield* h()); } finally { out('g fin'); } }
  let it = g(); it.next(); out('throw', it.throw(1).value); it.next();
  it = g(); it.next(); out('return', it.return(3).value);
  function* over() { yield* [1, 2]; }
  it = over(); it.next(); out('no throw', kind(() => it.throw(7)));
  out('radix', [NaN, Infinity, -Infinity, -0.5, 1e300, 5e-324, 255.5, 0.1].map((n) => n.toString(16).slice(0, 80)), (1 / 3).toString(3), (-1e-7).toString(36));
  const highPrecision = 100.9;
  out('fractional digits', (2.5).toFixed(-0.1), (1).toFixed(highPrecision), (1.25).toFixed(NaN));
  out('fixed', [-0, 1e21, -1e21, Infinity, 1.005, 2.5, -2.5, -1e-7].map((n) => [n.toFixed(0), n.toFixed(2)]));
  out('locale', (-0).toLocaleString('en-US'), (1e21).toLocaleString('en-US'), (6.195).toLocaleString('en-US', { maximumFractionDigits: 1 }), (2).toLocaleString('en-US', { minimumFractionDigits: 2 }), Number.parseInt === parseInt, Number.parseFloat === parseFloat);
  const m = [1, 2, 3], s = [3, 2, 1];
  out('grown', m.map((x) => (m.push(9), x)), m, s.sort((a, b) => (s.length < 4 && s.push(0), a - b)));
  const box = { toString() { out('to text'); return 'b'; } };
  const side = () => { out('side'); return 's'; };
  out('text order', `${box}${side()}`, box + '' + side());
  const px = new Proxy({ x: 1 }, { get: (t, k) => t[k] * 10 });
  out('proxy', Object.entries(px), Object.values(px));
  const re = /[\uD800-\uDFFF]/g;
  out('units', '\uD83D\uDE00'.replace(re, '?'), '\uD83D\uDE00'.match(/./g).length, '\uD83D\uDE00'.match(/./gu).length);
  out('long keys', Object.keys({ x: 1, 1700000000: 1, 4294967295: 1, 2147483648: 1, 2: 1 }));
  out('zone', new Date(0).getTimezoneOffset() === 0 ? 1 / new Date(0).getTimezoneOffset() > 0 : true);
}
(async () => {
  async function* one() { try { yield 1; } finally { out('one fin'); } }
  (async () => { for await (const v of one()) break; out('left'); })();
  for (let i = 0; i < 4; i++) { await 1; out('tick', i); }
})();
{
  // More of the fuzzer's finds.
  const kind = (f) => { try { return f(); } catch (e) { return e.constructor.name; } };
  class B { set v(x) { this.got = x; } get v() { return this.got; } }
  // oxlint-disable-next-line eslint/operator-assignment
  class C extends B { run() { super.v = 2; super.v += 3; super.v++; super.w = 1; super['w'] += 4; return [super.v = super.v + 1, this.got, this.w, Object.keys(this)]; } }
  out('super writes', new C().run());
  // oxlint-disable-next-line eslint/no-undef
  out('delete nothing', kind(() => delete undefined_.a), kind(() => { let u; delete u.a; }), kind(() => { const n = null; delete n[0]; }), delete 'x'.zz);
  let i = 0;
  const box = { valueOf() { out('valueOf', i); return 6; } };
  out('convert after', box - (i++, 1), box * ++i, box % (i = 4));
  // oxlint-disable-next-line unicorn/error-message
  let a = box; a -= (i++, 1); const o = { k: box }; o.k &= (i++, 7); out('compound', a, o.k, kind(() => { o.k = box; o.k |= (() => { throw new TypeError(); })(); }));
  out('empty split', ''.split(/$/g, 2), ''.split(/x/), ''.split(''));
  function* g() { yield 1; }
  async function* ag() { yield 1; }
  out('iterables', typeof g()[Symbol.asyncIterator], typeof ag()[Symbol.iterator], kind(() => [...ag()]));
}
(async () => {
  async function* over() { yield* (function* () { yield Promise.resolve('p'); return Promise.resolve('r'); })(); }
  for await (const v of over()) out('over', v);
  async function* left() { yield* (async function* () { yield 'x'; })(); }
  (async () => { const it = left(); await it.next(); out('returned', (await it.return(Promise.resolve(9))).value); })();
  for (let i = 0; i < 6; i++) { await 1; out('turn', i); }
})();
{
  const named = [];
  'é1 a2'.replace(/(?<L>[a-zé])(?<D>\d)/g, (...g) => { named.push(g[g.length - 1].L + g[g.length - 1].D); return ''; });
  out('named groups of wide text', named);
  out('past the end', 'abc'.indexOf('', 99), 'é'.indexOf('', 99), 'abc'.indexOf('c', 99));
  // oxlint-disable-next-line eslint/prefer-exponentiation-operator
  out('pow of one', Math.pow(1, NaN), Math.pow(-1, Infinity), 1 ** Infinity, Math.pow(NaN, 0));
  // oxlint-disable-next-line eslint/radix
  out('parse int', parseInt('9007199254740991', 36), parseInt('9007199254740993', 36), parseInt('9007199254740993'), parseInt('123456789012345678901234567890', 7), parseInt('-0'));
}
out('zeros', [Math.min(0, -0), Math.max(-0, 0), Math.min(-0, 0), Math.max(0, -0)].map((n) => 1 / n), Math.hypot(Infinity, NaN), Math.hypot(3, 4), Math.hypot(1e300, 0));
{
  class B { hi(x) { return 'B hi ' + x; } }
  B.prototype.k = 'kv';
  class C extends B { run(n) { return [super['hi'](n), super[n === 1 ? 'k' : 'hi'], super['no']?.(), super['hi']?.(2)]; } }
  out('computed super', new C().run(1));
  out('string keys', Object.keys('a\uD83D\uDE00'), Object.entries('é\uD83D\uDE00').length);
  out('ties', (2.5).toExponential(0), (-2.5).toExponential(0), (2.5).toPrecision(1), (1.25).toPrecision(2), (125).toPrecision(2), (0.000125).toExponential(1));
}
{
  // Without `u` a pattern sees the halves of a surrogate pair.
  const flag = '\uD83C\uDDE9';
  // oxlint-disable-next-line eslint/no-misleading-character-class
  out('pairs', [/\uD83C\uDDE9/, /\uD83C[\uDDE6-\uDDFF]/, /^(?:\uD83C[\uDDE6-\uDDFF]){1}$/, /^..$/, /[\uD83C\uDDE9]{2}/, /🇩/, /\\uD83C/].map((re) => re.test(flag)), flag.replace(/\uD83C\uDDE9/g, 'F'), flag.match(/[\uD800-\uDFFF]/g).length, /^.$/u.test(flag), /\uD83C\uDDE9/.test('a\uD83C\uDDE9'), /\uD83C\uDDE9/.test('ab'));
}
{
  // A value that is no object takes no property.
  const say = (f) => { try { return f(); } catch (e) { return `${e.constructor.name}: ${e.message}`; } };
  Object.defineProperty(Number.prototype, 'told', { configurable: true, set(x) { out('told', typeof this, x); } });
  for (const v of [5, 'abc', true, 7n]) out('on a value', say(() => (v.x = 1)), say(() => (v['y'] = 2)), say(() => (v.told = v)), say(() => v.x++));
  out('on a text', say(() => { 'abc'.length = 1; }), say(() => { 'abc'[1] = 'x'; }), say(() => { 'abc'[3] = 'x'; }), say(() => { (5).toFixed = 1; }));
  let ran = 0; out('after its value', say(() => { (5).x = ran++; }), ran);
  delete Number.prototype.told;
}
{
  // Callbacks of array methods that are written there, and what makes them differ from a loop.
  const say = (f) => { try { return f(); } catch (e) { return e instanceof Error ? e.constructor.name : e; } };
  // oxlint-disable-next-line eslint/prefer-const
  const a = [3, 1, 2], seen = []; let k = 10;
  out('loops', a.map((x, i, all) => x * k + i + all.length), a.filter((x) => x > 1), a.some((x) => x === 2), a.every((x) => x > 1), a.find((x) => x < 3), a.find((x) => x > 5), a.findIndex((x) => x === 2), a.findIndex(() => false), a.reduce((s, x) => s + x), a.reduce((s, x, i, all) => s + x * i + all.length, 0.5), [...a].sort((x, y) => x - y), a.forEach((x) => { seen.push(x); }), seen);
  out('grows', a.map((x, i) => { if (i < 5) a.push(x); return x; }), a.filter((x, i) => { a.length = 3; return i % 2 === 0; }), a);
  // oxlint-disable-next-line unicorn/prefer-native-coercion-functions
  const holes = [1, , 3]; let n = 0; out('holes', holes.map((x) => { n++; return x; }), n, 1 in holes.map((x) => x), holes.filter(() => true), holes.find((x) => x === undefined), holes.findIndex((x) => x === undefined), holes.reduce((s, x) => s + x), holes.every((x) => x), holes.some((x) => !x));
  out('fail', say(() => a.forEach((x) => { if (x === 1) throw 'at ' + x; n++; })), n, say(() => [].reduce((s, x) => s)), say(() => [].reduce((s, x) => s, 7)), say(() => null.map((x) => x)), say(() => ({}).map((x) => x)), say(() => ({ map: 1 }).map((x) => x)));
  class List extends Array { sum() { return this.reduce((s, x) => s + x, 0); } }
  const list = List.from([1, 2]); out('species', list.map((x) => x + 1) instanceof List, list.filter(() => true).sum(), list.sum());
  const own = [1]; own.map = function (f) { return ['own', f(5, 6, 7), this.length, typeof f, f.length, f.name]; }; out('own', own.map((x, y) => x * y), ({ map: (f, ...more) => [f(1), more] }).map((x) => x + 1));
  out('text', say(() => 'ab'.map((x) => x)), new Map([[1, 2]]).forEach((v, k2) => { seen.push(v, k2); }), new Set([4]).forEach((v) => { seen.push(v); }), seen, new Uint8Array([1, 2]).map((x) => x * 200));
  function T() { this.f = 2; this.g = [1, 2].map((x) => x * this.f); this.h = [1].map(function () { return this === undefined; }); this.i = [1].map(function () { return arguments.length; }); this.j = [5].map((...r) => r.length); } out('this', new T());
  const fs = []; for (let i = 0; i < 3; i++) [i].forEach((x) => { fs.push(() => x * 10 + i); }); out('captures', fs.map((f) => f()));
  let c = [2, 1]; out('order', (seen.length = 0, c).map((x) => (c = null, x)), c, [1, 2].reduce((s, x) => s + x, (seen.push('first'), 1)), seen);
  const maybe = (o) => o?.map((x) => x + 1), deep = (o) => o?.list?.filter((x) => x).length, deeper = (o) => o.list?.reduce((s, x) => s + x, 1)?.toFixed(1); out('maybe', maybe(undefined), maybe([1]), deep({}), deep(null), deep({ list: [0, 1] }), deeper({}), deeper({ list: [1] }));
  let calls = 0; const sorted = [5, 3, 9, 1].sort((x, y) => { calls++; return x - y; }); out('sorted', sorted, calls > 3, say(() => [2, 1].sort((x, y) => { throw 'order'; })), [3, undefined, 1, , 2].sort((x, y) => y - x), say(() => Object.freeze([2, 1]).sort((x, y) => x - y).length), [1, 2, 3].sort(() => 'x'), [2, 1].sort((x, y) => ({ valueOf: () => x - y })));
  const nested = (t) => t.map((r) => r.filter((x) => x % 2).map((x) => x * t.length)); out('nested', nested([[1, 2, 3], [4, 5]]));
  function* gen() { const got = yield 1; yield [1, 2].map((x) => x + got); try { yield [1].map((x) => { throw x + got; }); } catch (e) { yield e; } } const g = gen(); g.next(); out('in a generator', g.next(5).value, g.next().value, [1, 2].map(function* (x) { yield x; }).map((x) => x.next().value));
  let depth = 0; const dive = () => { depth++; [1].forEach(() => dive()); }; out('endless', say(dive).slice(0, 10), depth > 50);
}
{
  // Methods with one function in the module, and calls that get another.
  const say = (f) => { try { return f(); } catch (e) { return e.constructor.name; } };
  class A { #n = 1; constructor(k) { this.k = k; } bump(by = 1, ...more) { this.#n += by; return this.#n * this.k + more.length; } deepest(n) { return n ? this.deepest(n - 1) : this.k; } async later(x) { return x + this.k; } *each2() { yield this.k; } static make1(k) { return new this(k); } whoAmI() { return typeof this; } endless() { return this.endless() + 1; } }
  const a = A.make1(2), b = new A(3), twice = (o, x) => o.bump(x); out('known', twice(a, 1), twice(b, 2), twice(a), a.bump(1, 2, 3), a.deepest(20), [...a.each2()]);
  b.bump = (x) => ['own', x]; out('own method', twice(b, 4), twice(a, 1)); out('another', twice({ bump(x) { return this === undefined ? 'no' : x; } }, 9));
  out('errors', say(() => twice(null, 1)), say(() => twice({}, 1)), say(() => twice({ bump: 3 }, 1)), say(() => A.prototype.bump.call({}, 1)), say(() => a.endless()).slice(0, 10));
  const was = A.prototype.bump; A.prototype.bump = function (x) { return 'new ' + this.k + x; }; out('replaced', twice(a, 1)); A.prototype.bump = was; out('back', twice(a, 1)); delete A.prototype.bump; out('gone', say(() => twice(a, 1)));
  const box = { reads: 0, valueIs() { return this.reads; }, ownArrow: () => 'arrow', get dynamic1() { this.reads++; return () => this.reads; } }; out('objects', box.valueIs(), box.ownArrow(), box.dynamic1(), box.dynamic1(), box.valueIs());
  Number.prototype.whoAmI = A.prototype.whoAmI; out('on a number', (5).whoAmI(), a.whoAmI()); delete Number.prototype.whoAmI; let o = a; out('order', o.whoAmI((o = null)), o); a.later(1).then((v) => out('later', v));
}
{
  // A place that reads by name sees other names, shapes, accessors and prototypes.
  const at = (o, k) => o[k], seen = []; const k1 = 'al' + 'pha', o1 = { alpha: 1, beta: 2 };
  class G { get alpha() { return 'got'; } } const proto = Object.create({ alpha: 'far' });
  for (const [o, k] of [[o1, k1], [o1, 'alpha'], [o1, 'beta'], [{ beta: 5, alpha: 6 }, 'alpha'], [new G(), 'alpha'], [proto, k1], [[7, 8], 1], [[7, 8], '1'], [[7], 'length'], ['text', 'length'], ['text', 2], [{ 1: 'one' }, '1'], [{ 1: 'one' }, 1], [{}, k1], [Object.assign([1], { alpha: 'on a list' }), 'alpha']]) seen.push(at(o, k));
  delete o1.alpha; seen.push(at(o1, k1)); o1.alpha = 9; seen.push(at(o1, k1)); Object.defineProperty(o1, 'alpha', { get: () => 'now a getter' }); seen.push(at(o1, 'alpha')); out('by name', seen);
  try { at(null, k1); } catch (e) { out('by name of null', e.constructor.name); }
}
{
  // List patterns of plain names take all their values at once.
  const say = (f) => { try { return f(); } catch (e) { return e.constructor?.name ?? e; } }, log = [];
  const steps = (n, more = {}) => ({ [Symbol.iterator]() { let i = 0; return { next() { log.push('next' + i); return { done: i >= n, value: i++ }; }, return() { log.push('return'); return {}; }, ...more }; } });
  // oxlint-disable-next-line eslint/no-empty-pattern, eslint/prefer-const
  const two = (v) => { const [x, y] = v; return [x, y]; }, gap = (v) => { let [, y, , z] = v; y = y ?? 'none'; return [y, z]; }, none = (v) => { const [] = v; return 'none'; };
  out('pull', two([1, 2, 3]), two([1]), two([, 2]), two('ab'), two(new Set([5])), two(new Map([[1, 2]])), two(steps(5)), two(steps(1)), gap([1, 2, 3, 4]), gap([1]), gap(steps(9)), none([1]), none(steps(1)), log);
  out('pull fails', say(() => two(null)), say(() => two(undefined)), say(() => two(5)), say(() => two({})), say(() => none(null)), say(() => two(steps(3, { next() { throw 'next'; } }))), say(() => two(steps(3, { return() { throw 'return'; } }))));
  log.length = 0; const seen = { [Symbol.iterator]: () => { let i = 0; return { next: () => ({ done: false, value: say(() => (i++ ? late : i)) }) }; } }; const [late, later] = seen; out('seen while it runs', late, later);
  // oxlint-disable-next-line eslint/prefer-const
  const map = new Map([['a', 1], ['b', 2], ['c', 3]]), got = []; for (const [k, v] of map) { got.push(k + v); if (k === 'a') { map.delete('b'); map.set('d', 4); } if (map.size > 9) break; } for (let [k, v] of Object.entries({ x: 1, y: 2 })) { k += '!'; got.push([k, v]); }
  for (const [k, v] of new Set([[1, 2], 'ab'])) got.push(v, k); for (const [, v] of map) got.push(v); for (const [k, v] of [[1], [, 2]]) got.push([k, v]); out('pairs', got);
  log.length = 0; out('pairs fail', say(() => { for (const [k, v] of steps(3)) got.push(k, v); }), say(() => { for (const [k, v] of [null]); }), log); const fs = []; for (const [k, v] of map) fs.push(() => k + v); out('pairs kept', fs.map((f) => f()));
  function* pairs() { for (const [k, v] of map) { const [p, q] = yield [k, v]; yield p + q; } } const it = pairs(); out('pairs in a generator', it.next().value, it.next([7, 8]).value, it.next().value);
}
{
  // Callbacks of typed arrays get the typed array, and its elements as they are then.
  const t = new Int16Array([5, 6, 7]), at = []; out('typed callbacks', t.every((x, i, l) => { l[i] = x + 1; return l === t; }), t, t.map((x, i, l) => (l[2] = 1, x + i)), t.reduce((s, x, i, l) => s + x * i + l.length, 0), t.reduceRight((s, x) => s + '-' + x), t.find((x, i, l) => l === t && i === 1), t.filter((x) => x > 1), t.forEach(function (x, i, l) { at.push(this.k, l === t); }, { k: 'own' }), at, t.findLastIndex((x) => x === 6));
}

{
  const nested = function([[a, b], [c, d]]) { return String(a * d + b * c); };
  const [[head], [, last]] = [[1], [2, 3]];
  const afterLoop = function() {
    // The destructured var bindings must remain in function scope.
    for (var [k, v] of [['a', 7]]) { /* exhaust the loop */ }
    // oxlint-disable-next-line eslint/block-scoped-var
    return k + v;
  };
  out('nested bindings', nested([[2n, 3n], [4n, 5n]]), head, last, afterLoop());
}

{
  const later = (a = b, b = 1) => a + b;
  const capture = (a = () => b, b = 1) => a();
  try { later(); } catch (e) { out('later parameter', e.name); }
  out('deferred default', capture(), later(2, 3));
  const generator = function* () { yield 1; };
  out('generator prototype', Object.getPrototypeOf(generator()) === generator.prototype);
}

{
  const order = [];
  const target = { total: 4 };
  const index = { toString() { order.push('convert'); return 'total'; } };
  const key = () => { order.push('key'); return index; };
  const previous = target[key()]++;
  const absent = null;
  try { --absent[key()]; } catch (e) { order.push(e.name); }
  out('computed update', previous, target.total, order);
}
