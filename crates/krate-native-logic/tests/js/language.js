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

// Tables of constants, which are parsed and not built.
const table = [{ n: -0, big: 1e21, small: 1.5e-9, on: !0, off: !1, no: null }, { "b c": "q\"\\\n\u0001 \u00e9 \ud83d\ude00", 2: `two`, 1: "one", a: [[], {}] }, { k: 1, k: 2 }];
console.log(Object.is(table[0].n, -0), table[0].big, table[0].small, table[0].on, table[0].off, table[0].no);
console.log(JSON.stringify(table[1]), Object.keys(table[1]).join(), table[2].k, Object.getPrototypeOf(table[2]) === Object.prototype);
