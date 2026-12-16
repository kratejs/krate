export function outer() {
  const t = 1;
  {
    function t2() {}
    function t() {}
    t();
  }
  return t;
}
