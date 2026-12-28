const a = 1;
export function f(a: number) {
  {
    const a = 2;
    {
      const a = 3;
      return a;
    }
  }
}
export function g() {
  const a = 1, a2 = 2;
  return () => { const a = 3; const a2 = 4; return a + a2; };
}
