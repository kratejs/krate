let count = 0;
export function f(flag: boolean) {
  if (flag) {
    var count = 2;
  }
  return count;
}
export function g(count: number) {
  var count = count + 1;
  return count;
}
