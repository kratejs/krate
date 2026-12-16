const a = 1, b = 2, rest = [];
export function f({ a, b = a, ...rest }: any) {
  return [a, b, rest];
}
export function g([a, , b = 3, ...rest]: number[]) {
  return a + b + rest.length;
}
export function h(obj: any) {
  const { a: { b }, c = b, ...rest } = obj;
  return [b, c, rest];
}
