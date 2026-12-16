const x = 1;
export function f(x: number): number;
export function f(x: string): string;
export function f(x: any) {
  return x;
}
declare const y: number;
export function g(y: number) {
  return y + x;
}
