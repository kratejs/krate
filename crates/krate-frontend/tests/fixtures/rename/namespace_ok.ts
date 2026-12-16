const A = 1;
const y = 0;
export namespace NS {
  export const value = A;
  const local = A;
  export function get(y: number) {
    return local + y + NS.value;
  }
  export class Box {
    v = y;
  }
}
namespace Other {
  const y = 2;
  console.log(y, A);
}
export function f(y: number) {
  return NS.get(y);
}
