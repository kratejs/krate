// The object of an assignment is evaluated before the value.
const vnode = { __c: { __E: 'kept' } };
const other = {};
let p;
const y = (p = other.__c = vnode.__c).__ = p.__E;
console.log(y, other.__c.__);
(p = { n: 1 }).m = p.n + 1;
console.log(p.n, p.m);
