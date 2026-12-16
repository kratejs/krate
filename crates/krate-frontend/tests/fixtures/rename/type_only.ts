type T = { a: number };
interface I {
  b: string;
}
const T2 = 1;
export function f(T: number, I: string): T {
  return { a: T + I.length + T2 };
}
export type { T, I };
