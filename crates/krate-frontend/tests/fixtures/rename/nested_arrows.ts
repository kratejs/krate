const a = 1;
export const f = (a: number) => (b: number) => (a: number) => a + b;
export const g = (b: number) => [b, a];
