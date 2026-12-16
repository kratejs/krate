const Red = 5;
export enum E {
  Red = 1,
  Green = Red * 2,
  Blue = E.Green + 1,
  Gray = Math.max(Red, 3),
}
export function f(Red: number) {
  return Red + E.Red;
}
