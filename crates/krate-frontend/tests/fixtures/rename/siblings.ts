const s = 1;
export function a() {
  const s = 2;
  return s;
}
export function b() {
  const s = 3;
  const g = (s: number) => s;
  return g(s);
}
