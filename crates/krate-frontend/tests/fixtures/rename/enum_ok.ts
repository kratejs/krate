const A = 1;
const x = 2;
export enum Color {
  Red,
  Green = Red + A,
  Blue = 'b',
}
const enum Flag {
  On = 1,
}
export function f(x: number) {
  return Color.Red + Flag.On + x;
}
export function g(A: number) {
  return A + x;
}
