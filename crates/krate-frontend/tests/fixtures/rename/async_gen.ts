const item = 1;
export async function* gen(list: number[]) {
  for await (const item of list) yield item;
}
export const f = async (item: number) => await Promise.resolve(item);
