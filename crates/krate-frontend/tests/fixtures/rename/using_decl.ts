const r = 1;
export function f() {
  using r = { [Symbol.dispose]() {} };
  return r;
}
