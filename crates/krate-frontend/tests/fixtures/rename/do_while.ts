const i = 0;
export function f() {
  let i = 0;
  do {
    const i2 = i;
    i++;
  } while (i < 3);
  while (i > 0) {
    const i = 1;
    return i;
  }
  return i;
}
