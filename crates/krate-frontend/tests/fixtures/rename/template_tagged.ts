const tag = (s: TemplateStringsArray) => s;
export function f(tag: number) {
  return `${tag}` + String.raw`${tag}`;
}
export const g = tag`x`;
