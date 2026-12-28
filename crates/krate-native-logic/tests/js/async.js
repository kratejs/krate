const lines = [];
const out = (name, ...v) => lines.push(name + ' ' + JSON.stringify(v));
const wait = (v) => new Promise((ok) => queueMicrotask(() => ok(v)));

async function add(a, b) { return (await a) + (await b) + f(await wait(1), await 2); }
function f(...x) { return x.length * 100; }
async function loops() {
  const got = [], fs = [];
  for (let i = 0; i < 3; i++) { got.push(i + (await wait(i))); fs.push(() => i); }
  for (const x of [1, 2]) got.push(await wait(x * 10));
  for await (const x of [wait('a'), 'b']) got.push(x);
  let n = 0;
  while ((await wait(n)) < 3) n++;
  got.push(n);
  return [got, fs.map((g) => g())];
}
async function tries() {
  const log = [];
  for (const how of ['throw', 'reject', 'return', 'none']) {
    log.push(await (async () => {
      try {
        if (how === 'throw') throw 'T';
        if (how === 'reject') await Promise.reject('R');
        if (how === 'return') return await wait('v');
        return 'n';
      } catch (e) {
        await wait();
        return 'caught ' + e;
      } finally {
        await wait();
        log.push('finally ' + how);
      }
    })());
  }
  return log;
}
async function* ticks(n) { for (let i = 0; i < n; i++) { const g = yield await wait(i); if (g) i = g; } }
async function shapes(x) {
  const { a, ...rest } = await wait({ a: 1, b: 2 });
  const o = { x, y: await wait(3), ...(await wait({ z: 4 })), [await wait('k')]: 5 };
  o.x += await wait(10);
  const list = [1, await wait(2), ...(await wait([3, 4]))];
  const t = `${await wait('t')}-${a}`;
  const c = (await wait(0)) ? 'yes' : await wait('no');
  return [a, rest, o, list, t, c, o?.y, (await wait(o))?.z, new Array(await wait(3)).length, Math.max(1, await wait(7), 3)];
}
const obj = { v: 6, async m() { const r = await wait(1); return this.v + r; }, arrow() { return (async () => { await wait(); return this.v + arguments.length; })(); } };

out('sync part');
const order = [];
setTimeout(() => order.push('timer'), 0);
Promise.resolve().then(() => order.push('p1')).then(() => order.push('p2'));
queueMicrotask(() => order.push('m1'));
(async () => { order.push('a0'); await null; order.push('a1'); await null; order.push('a2'); })();
order.push('end');

(async () => {
  out('add', await add(1, wait(2)));
  out('loops', await loops());
  out('tries', await tries());
  const all = [];
  for await (const x of ticks(3)) all.push(x);
  const g = ticks(9);
  all.push(await g.next(), await g.next(7), await g.return('r'), await g.next());
  out('async generator', all);
  out('shapes', await shapes(5));
  out('methods', await obj.m(), await obj.arrow(1, 2));
  out('combinators', await Promise.all([1, wait(2)]), await Promise.allSettled([1, Promise.reject('x')]), await Promise.race([wait('first'), new Promise(() => {})]));
  out('chain', await Promise.reject(1).catch((e) => e + 1).finally(() => 99).then((x) => ({ then: (ok) => ok(x * 2) })));
  out('order', order);
  try { await (async () => { null.x; })(); } catch (e) { out('error', e.name); }
  await new Promise((ok) => setTimeout(ok, 5));
  out('timers', order.at(-1));
  for (const l of lines) console.log(l);
})();

async function closing() {
  const log = [];
  const src = () => ({ [Symbol.asyncIterator]() { let i = 0; return { next: async () => ({ done: i > 2, value: i++ }), return: async () => { await 0; log.push("return"); return {} } } } });
  for await (const x of src()) break;
  log.push("after break");
  const r = await (async () => { for await (const x of src()) return "value " + x })();
  log.push(r);
  try { for await (const x of src()) throw new Error("body") } catch (e) { log.push(e.message) }
  const s = (function () { let i = 0; return { [Symbol.iterator]() { return this }, next: () => ({ value: i++ }), return() { log.push("sync return"); return {} } } })();
  for (const x of s) { await 0; if (x) break }
  console.log(log.join());
}
closing();

// Promise for classes that extend it, and its statics on them.
{
  const log = [];
  class P extends Promise {
    constructor(run) {
      log.push('made');
      super(run);
    }
  }
  const a = P.resolve(1);
  const b = a.then((x) => x + 1);
  const all = P.all([a, b, 3]);
  const w = P.withResolvers();
  w.resolve('w');
  console.log('subclass', a instanceof P, b instanceof P, all instanceof P, w.promise instanceof P, P.resolve(a) === a, Promise.resolve(a) === a, P[Symbol.species] === P, Object.prototype.toString.call(a));
  all.then((v) => console.log('all', v.join(), log.length > 3));
  P.reject(new Error('no')).finally(() => log.push('finally')).catch((e) => console.log('rejected', e.message, log.includes('finally')));
  let calls = 0;
  const own = Promise.resolve;
  Promise.resolve = function (v) { calls++; return own.call(this, v); };
  Promise.race([1, 2]).then((v) => { console.log('race', v, calls); Promise.resolve = own; });
  Promise.all(undefined).catch((e) => console.log('not iterable', e.constructor.name));
  Promise.any([Promise.reject(1), Promise.reject(2)]).catch((e) => console.log('any', e.constructor.name, e.errors.join()));
  Promise.allSettled([1, Promise.reject(2)]).then((r) => console.log('settled', r.map((x) => x.status).join()));
  Promise.try((x) => x * 2, 21).then((v) => console.log('try', v));
  const thenable = { then(f) { f('thenable'); } };
  Promise.resolve(thenable).then((v) => console.log(v));
  try { Promise.resolve.call(1); } catch (e) { console.log('bad this', e.constructor.name); }
  try { new Promise(1); } catch (e) { console.log('bad executor', e.constructor.name); }
}

// Generators: parameters at the call, awaited yields; `super` in literals.
{
  const bad = () => { throw new Error('param'); };
  function* g(a = bad()) { yield a; }
  const later = (v, no) => new Promise((ok, bad) => (no ? bad(v) : ok(v)));
  async function* h({ x } = {}) { yield later(x); yield later(new Error('yielded'), true); }
  let threw = '';
  try { g(); } catch (e) { threw = e.message; }
  let ran = 0;
  function* k(a = ++ran) { yield a; }
  const made = k();
  console.log('params', threw, ran, made.next().value, k(5).return(9).value, ran);
  const it = h({ x: 'first' });
  it.next().then((r) => console.log('awaited', r.value));
  it.next().catch((e) => console.log('rejected yield', e.message));
  const base = { hi() { return 'hi ' + this.n; }, get who() { return 'base ' + this.n; } };
  const o = { __proto__: base, n: 'o', hi() { return super.hi() + '!'; }, get who() { return super.who; }, later() { return () => super.hi(); } };
  console.log('super', o.hi(), o.who, o.later()());
}

(async () => {
  const log = [];
  const source = {
    [Symbol.iterator]() { return this; },
    next() { return { done: false, value: 1 }; },
    return(v) { log.push(arguments.length); return { done: true, value: Promise.resolve(v) }; }
  };
  for await (const value of source) {
    log.push(value);
    if (value) break;
  }
  const delegate = async function* () { yield* source; };
  const it = delegate();
  await it.next();
  log.push((await it.return(4)).value);
  const unopened = delegate();
  log.push((await unopened.return(Promise.resolve(5))).value);
  console.log('async delegation', JSON.stringify(log));
})();
