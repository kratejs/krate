const value = 0;
const other = 1;
export namespace N {
  export const value = 1;
  export let other = value + 1;
  export function read() {
    return value + other;
  }
  export namespace Inner {
    export const deep = value;
  }
  namespace Types {
    export type X = number;
  }
}
export namespace A.B {
  export const c = 1;
}
export function f(M: number, value: number) {
  return M + value + A.B.c + N.read();
}
