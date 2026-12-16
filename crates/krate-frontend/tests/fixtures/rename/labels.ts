const outer = 1;
export function f(list: number[][]) {
  outer: for (const row of list) {
    for (const outer of row) {
      if (outer) continue outer;
      break outer;
    }
  }
  return outer;
}
