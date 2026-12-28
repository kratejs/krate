const m = 1;
export const o = {
  m,
  method(m: number) {
    return m;
  },
  get g() {
    const m = 2;
    return m;
  },
  [m]: m,
};
