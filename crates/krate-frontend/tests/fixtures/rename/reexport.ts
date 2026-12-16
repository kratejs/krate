export { a, b as c } from './mod';
export * as ns from './ns';
export function f(a: number, ns: number, b: number) {
  return a + ns + b;
}
