const e = new Error('x');
export function f() {
  try {
    throw e;
  } catch (e) {
    const err = e;
    return err;
  }
}
export function g() {
  try {
    return 1;
  } catch ({ message: e }) {
    return e;
  }
}
export function h() {
  try {
    return 1;
  } catch {
    return e;
  }
}
