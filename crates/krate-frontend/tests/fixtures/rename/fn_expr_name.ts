const fact = 1;
export const f = function fact(n: number): number {
  return n <= 1 ? 1 : n * fact(n - 1);
};
export const g = function (fact: number) {
  return fact;
};
