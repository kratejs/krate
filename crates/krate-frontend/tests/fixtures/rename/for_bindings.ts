const i = 0, k = 'k', v = 1;
export function f(list: number[], obj: Record<string, number>) {
  let total = 0;
  for (let i = 0; i < list.length; i++) total += list[i];
  for (const v of list) total += v;
  for (const k in obj) total += obj[k];
  for (const [k, v] of Object.entries(obj)) total += v + k.length;
  return total + i;
}
export function g(list: number[]) {
  for (var v of list) {}
  return v;
}
