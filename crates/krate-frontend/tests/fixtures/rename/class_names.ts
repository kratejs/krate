class A {}
export function f() {
  class A {
    m(A: number) {
      return A;
    }
  }
  return new A();
}
export const C = class A {
  static make() {
    return new A();
  }
};
export { A };
