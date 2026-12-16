const A = 1;
export enum Color {
  Red,
  Green = Red + A,
}
export namespace NS {
  export const value = A;
  const A = 2;
  export function get() {
    return A;
  }
}
export function f(Color: number) {
  return Color;
}
