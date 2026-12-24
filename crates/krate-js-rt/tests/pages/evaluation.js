// The order in which the parts of an expression are evaluated.
const out = [];
const say = (...v) => out.push(v.map((x) => JSON.stringify(x)).join(' '));
let a, i, o, k;

// a[k] = v
a = [1, 2, 3]; i = 3;
a[--i] = a[i] + 10; say(a, i);
i = 0; a[i++] = a[i] * 100; say(a, i);
i = 0; a[i] = ++i; say(a, i);
a = [0, 0]; k = 0; a[k] = (k = 1); say(a, k);
o = { p: 1 }; const first = o; o[(o = { p: 2 }, 'p')] = o.p; say(first, o);

// a.b = v, with what the base does
const log = [];
const base = { get g() { log.push('get'); return this.t; }, t: {} };
base.g.x = log.push('value'); say(log.splice(0));
base.g['y'] = log.push('value'); say(log.splice(0));
o = { n: 1 }; const was = o; o.n = (o = { n: 5 }, 2); say(was, o);
function make() { log.push('make'); return {}; }
make().z = log.push('value'); say(log.splice(0));

// a[k] op= v
a = [1, 2, 3]; i = 0; a[i] += i++; say(a, i);
i = 3; a[--i] += a[i]; say(a, i);
i = 0; a[i++] -= (i = 2); say(a, i);
o = { n: 1 }; const kept = o; o.n += (o = { n: 100 }, 2); say(kept, o);
base.g.x += log.push('value'); say(log.splice(0), base.t.x);
let x = 1; x += (x = 5); say(x);

// updates
a = [1, 2, 3]; i = 0; a[i++]++; say(a, i);
--a[++i]; say(a, i);

// logical assignment
a = [0, 1]; i = 0; a[i++] ||= i + 10; say(a, i);
a[i++] &&= i + 20; say(a, i);
o = {}; o.q ??= log.push('value'); o.q ??= log.push('again'); say(o, log.splice(0));

// destructuring into members
a = []; i = 0; [a[i++], a[i++]] = [i + 5, i + 6]; say(a, i);
a = []; i = 0; ({ p: a[i++], q: a[i] = i } = { p: i }); say(a, i);
base.g.d = 0; [base.g.d] = [log.push('value')]; say(log.splice(0));

// delete
a = [1, 2, 3]; i = 0; delete a[i++]; say(a, i);

// calls
o = { m(v) { return ['m', this === was, v]; } }; const callee = o;
say(o.m((o = null, 1)).slice(0, 1));
o = callee; k = 'm'; say(o[k]((k = 'none', 2))[2], k);
a = [(v) => ['zero', v], (v) => ['one', v]]; i = 0; say(a[i++](i++), i);

// binary operands
a = [1, 2]; i = 0; say(a[i] + i++, a[i] + a[--i], i);
globalThis.__surface = out.join('\n');
console.log(out.join('\n'));
