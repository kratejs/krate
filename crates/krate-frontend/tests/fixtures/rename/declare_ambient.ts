declare const g: number;
declare function h(x: number): number;
declare class K {}
declare module 'm' {
  const g: number;
}
declare global {
  interface Window {
    g: number;
  }
}
export function f(g: number, h: number, K: number) {
  return g + h + K;
}
