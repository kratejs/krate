const a = 1;
function b() {}
export { a, b as c };
export default a;
export function f(a: number, b: number) {
  return a + b;
}
