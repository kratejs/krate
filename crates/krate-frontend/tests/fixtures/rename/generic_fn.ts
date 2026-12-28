const T = 1;
export function id<T>(x: T): T {
  return x;
}
export function g<U>(T: U) {
  return T;
}
