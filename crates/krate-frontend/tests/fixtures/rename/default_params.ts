const d = 1;
export function f(a = d, d2 = a, { d } = { d: 2 }) {
  return a + d2 + d;
}
