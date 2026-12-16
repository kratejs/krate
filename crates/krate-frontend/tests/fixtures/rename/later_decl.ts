export function f() {
  const x2 = 1;
  const g = (x: number) => x + x2;
  return g;
}
const x = 0;
export const y = x;
