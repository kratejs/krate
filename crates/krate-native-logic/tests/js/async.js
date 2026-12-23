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
