export function f() {
  try {
    return 1;
  } catch (e) {
    var e = 2;
    return e;
  }
}
