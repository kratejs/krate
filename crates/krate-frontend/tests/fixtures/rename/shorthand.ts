const name = 'n';
const value = 1;
export function f(name: string) {
  const value = 2;
  return { name, value, other: name };
}
export function g(o: any) {
  let name;
  ({ name } = o);
  ({ value: name } = o);
  return name;
}
export function h({ name = 'x' }) {
  return { name };
}
