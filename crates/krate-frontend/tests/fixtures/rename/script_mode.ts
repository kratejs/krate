const a = 1;
function f(a: number) {
  return a + this;
}
f(a);
