const arguments2 = 1;
export function f() {
  return arguments.length + arguments2;
}
export class K {
  x = 1;
  m(arguments2: number) {
    return this.x + arguments2;
  }
}
