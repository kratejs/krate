const a = 1;
const a2 = 2;
const a3 = 3;
export function f(a: number) {
  const a4 = 4;
  return (a2: number) => a + a2 + a4;
}
export { a2, a3 };
