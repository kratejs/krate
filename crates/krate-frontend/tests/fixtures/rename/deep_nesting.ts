const n = 0;
export function f() {
  const n = 1;
  return () => {
    const n = 2;
    return () => {
      const n = 3;
      return [n, () => { const n = 4; return n; }];
    };
  };
}
