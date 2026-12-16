const mod = './a';
export async function f(mod: string) {
  return import(mod);
}
