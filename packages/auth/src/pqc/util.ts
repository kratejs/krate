/** A small bounded cache from a seed to its expanded key. Oldest entries go first. */
export function seedCache<T>(limit = 8): (seed: Uint8Array, make: () => T) => T {
  const map = new Map<string, T>();
  return (seed, make) => {
    let key = "";
    for (const b of seed) key += String.fromCharCode(b);
    const hit = map.get(key);
    if (hit !== undefined) return hit;
    const value = make();
    if (map.size >= limit) map.delete(map.keys().next().value!);
    map.set(key, value);
    return value;
  };
}

export function randomSeed(length: number): Uint8Array {
  return globalThis.crypto.getRandomValues(new Uint8Array(length));
}

export function expectLength(what: string, bytes: Uint8Array, length: number): void {
  if (!(bytes instanceof Uint8Array) || bytes.length !== length) throw new Error(`${what} must be ${length} bytes`);
}
