import { afterEach, describe, expect, it, vi } from "vitest";

afterEach(() => vi.resetModules());

describe("builtin provider load", () => {
  it("retries the noble import after a failed load", async () => {
    vi.resetModules();
    const { createCryptoSuite, nobleLoader } = await import("./suite");
    const real = nobleLoader.load;
    let calls = 0;
    nobleLoader.load = () => {
      if (calls++ === 0) return Promise.reject(new Error("transient import failure"));
      return real();
    };
    const hash = createCryptoSuite([]).hash("SHA-256");
    await expect(hash.digest(new Uint8Array([1]))).rejects.toThrow("transient import failure");
    expect(await hash.digest(new Uint8Array([1]))).toHaveLength(32);
    expect(calls).toBe(2);
  });
});

describe("keyId cache", () => {
  it("retries after a failed derivation", async () => {
    const { keyId } = await import("../crypto");
    const { createCryptoSuite } = await import("./suite");
    const real = createCryptoSuite([]);
    let fail = true;
    const suite = {
      ...real,
      hash: (alg: any) => ({
        ...real.hash(alg),
        hkdf: async (...args: [Uint8Array, Uint8Array, Uint8Array, number]) => {
          if (fail) {
            fail = false;
            throw new Error("transient");
          }
          return real.hash(alg).hkdf(...args);
        },
      }),
    } as typeof real;
    await expect(keyId(suite, "secret")).rejects.toThrow("transient");
    expect(await keyId(suite, "secret")).toMatch(/^[A-Za-z0-9_-]{8}$/);
  });
});
