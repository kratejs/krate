let a = 0, b = 0;
export function f(o: any) {
  let a, b;
  [a, b = 1] = o;
  ({ a, b = 2 } = o);
  ({ x: a, ...b } = o);
  for ({ a } of o) {}
  return a + b;
}
