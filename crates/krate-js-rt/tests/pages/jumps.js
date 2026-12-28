// A break out of a label from inside a try.
function f(t, e) {
  exit: if (t[0] === 'o') console.log('on', t);
  else {
    if (t !== 'width' && t in e) try { e[t] = 1; break exit; } catch {}
    console.log('after', t);
  }
  return t;
}
f('className', { className: 0 });
f('width', {});
f('onx', {});
function g(n) {
  a: { b: { try { if (n === 1) break a; if (n === 2) break b; } finally { console.log('finally', n); } console.log('in b', n); } console.log('in a', n); }
  for (let i = 0; i < 2; i++) { c: { try { if (i === 0) break c; } catch {} console.log('loop', i); } }
  console.log('end', n);
}
g(1); g(2); g(3);
