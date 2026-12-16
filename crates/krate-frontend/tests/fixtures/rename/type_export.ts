type T = number;
const v: T = 1;
const T2 = 2;
export { T, v };
export default T;
export function f(T: number, v: number) {
  return T + v + T2;
}
