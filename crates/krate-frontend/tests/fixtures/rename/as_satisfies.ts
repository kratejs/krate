const v = 1;
export function f(v: unknown) {
  return (v as number) + (v satisfies unknown as number) + (<number>v);
}
