const o = { a: 1 };
export function f(o?: { a: number }) {
  return o?.a ?? o!.a;
}
