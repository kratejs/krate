import { constants, createHash, generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { AuthError } from "../errors.js";
import { makeAuth, testSuite } from "../test-utils";
import { mlDsa, mlKem, pqc, xWing } from "../pqc/index";
import { noble } from "./noble";
import { node } from "./node";
import { createCryptoSuite } from "./suite";
import type { CryptoProvider, HashAlg, KemAlg, SignatureAlg } from "./types";
import { webcrypto } from "./webcrypto";


const providers: Array<[string, CryptoProvider]> = [
  ["noble", noble()],
  ["node", node()],
  ["webcrypto", webcrypto()],
];
const names = providers.map(([n]) => n);
const get = (name: string) => providers.find(([n]) => n === name)![1];

const bytes = (n: number, start = 0) => Uint8Array.from({ length: n }, (_, i) => (i * 31 + start) & 0xFF);
const enc = (s: string) => new TextEncoder().encode(s);
const hexOf = (b: Uint8Array) => Buffer.from(b).toString("hex");
const HASHES: HashAlg[] = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"];

describe("hashes", () => {
  it("matches a known SHA-256 vector", async () => {
    for (const [, p] of providers) {
      expect(hexOf(await p.hash!("SHA-256")!.digest(enc("abc")))).toBe("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
  });

  for (const alg of HASHES) {
    it(`gives identical ${alg} digest, hmac and hkdf across providers`, async () => {
      const out = await Promise.all(
        providers.map(async ([, p]) => {
          const h = p.hash!(alg)!;
          return [
            hexOf(await h.digest(bytes(1000))),
            hexOf(await h.hmac(bytes(20, 3), bytes(77, 5))),
            hexOf(await h.hmac(new Uint8Array(0), enc("empty key"))),
            hexOf(await h.hkdf(bytes(32), bytes(16, 9), enc("info"), 42)),
            hexOf(await h.hkdf(bytes(32), new Uint8Array(0), new Uint8Array(0), 64)),
          ];
        }),
      );
      expect(out[1]).toEqual(out[0]);
      expect(out[2]).toEqual(out[0]);
    });
  }
});

describe("A256GCM", () => {
  const key = bytes(32, 1);
  const nonce = bytes(12, 2);
  for (const from of names) {
    for (const to of names) {
      it(`seals with ${from} and opens with ${to}`, async () => {
        const msg = enc("attack at dawn");
        const aad = enc("header");
        const sealed = await get(from).aead!("A256GCM")!.seal(key, nonce, msg, aad);
        expect(sealed).toHaveLength(msg.length + 16);
        const open = get(to).aead!("A256GCM")!;
        expect(await open.open(key, nonce, sealed, aad)).toEqual(msg);
        const tampered = Uint8Array.from(sealed);
        tampered[0] ^= 1;
        await expect(Promise.resolve().then(() => open.open(key, nonce, tampered, aad))).rejects.toThrow();
        await expect(Promise.resolve().then(() => open.open(key, nonce, sealed, enc("other")))).rejects.toThrow();
        await expect(Promise.resolve().then(() => open.open(key, nonce, sealed))).rejects.toThrow();
      });
    }
  }

  it("seals identically across providers", async () => {
    const sealed = await Promise.all(providers.map(async ([, p]) => hexOf(await p.aead!("A256GCM")!.seal(key, nonce, enc("same"), enc("aad")))));
    expect(sealed[1]).toBe(sealed[0]);
    expect(sealed[2]).toBe(sealed[0]);
  });

  it("handles empty plaintext and no aad", async () => {
    for (const [, p] of providers) {
      const a = p.aead!("A256GCM")!;
      const sealed = await a.seal(key, nonce, new Uint8Array(0));
      expect(sealed).toHaveLength(16);
      expect(await a.open(key, nonce, sealed)).toHaveLength(0);
    }
  });
});

describe.each(["ES256", "EdDSA"] as const)("%s", (alg) => {
  const seed = bytes(32, 7);
  const message = enc("signed message");

  it("derives the same public key from a seed in every provider", async () => {
    const keys = await Promise.all(providers.map(async ([, p]) => p.signature!(alg)!.generateKey!(seed)));
    for (const k of keys) {
      expect(hexOf(k.privateKey)).toBe(hexOf(seed));
      expect(hexOf(k.publicKey)).toBe(hexOf(keys[0]!.publicKey));
    }
    expect(keys[0]!.publicKey).toHaveLength(alg === "ES256" ? 65 : 32);
  });

  it("generates random keys that sign and verify", async () => {
    for (const [, p] of providers) {
      const scheme = p.signature!(alg)!;
      const a = await scheme.generateKey!();
      const b = await scheme.generateKey!();
      expect(hexOf(a.publicKey)).not.toBe(hexOf(b.publicKey));
      expect(await scheme.verify(a.publicKey, message, await scheme.sign!(a.privateKey, message))).toBe(true);
    }
  });

  for (const from of names) {
    for (const to of names) {
      it(`signs with ${from} and verifies with ${to}`, async () => {
        const key = await get(from).signature!(alg)!.generateKey!(seed);
        const sig = await get(from).signature!(alg)!.sign!(key.privateKey, message);
        expect(sig).toHaveLength(64);
        const verifier = get(to).signature!(alg)!;
        expect(await verifier.verify(key.publicKey, message, sig)).toBe(true);
        expect(await verifier.verify(key.publicKey, enc("other"), sig)).toBe(false);
        const bad = Uint8Array.from(sig);
        bad[10] ^= 0x80;
        expect(await verifier.verify(key.publicKey, message, bad)).toBe(false);
      });
    }
  }

  it("returns false, never throws, for malformed input", async () => {
    const pub = (await providers[0]![1].signature!(alg)!.generateKey!(seed)).publicKey;
    for (const [, p] of providers) {
      const v = p.signature!(alg)!;
      expect(await v.verify(pub, message, new Uint8Array(0))).toBe(false);
      expect(await v.verify(pub, message, new Uint8Array(63))).toBe(false);
      expect(await v.verify(pub, message, new Uint8Array(64))).toBe(false);
      expect(await v.verify(new Uint8Array(5), message, new Uint8Array(64))).toBe(false);
      if (alg === "ES256") expect(await v.verify(new Uint8Array(pub.length), message, new Uint8Array(64))).toBe(false);
    }
  });
});

describe("ES256 high-S", () => {
  it("accepts a high-S signature in every provider", async () => {
    const n = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551n;
    const key = await noble().signature!("ES256")!.generateKey!();
    const msg = enc("high s");
    const sig = await noble().signature!("ES256")!.sign!(key.privateKey, msg);
    const s = BigInt("0x" + hexOf(sig.subarray(32)));
    const high = Uint8Array.from(sig);
    high.set(Buffer.from((n - s).toString(16).padStart(64, "0"), "hex"), 32);
    for (const [, p] of providers) expect(await p.signature!("ES256")!.verify(key.publicKey, msg, high)).toBe(true);
  });
});

describe("RS256 verify", () => {
  const pair = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const spki = new Uint8Array(pair.publicKey.export({ format: "der", type: "spki" }));
  const message = enc("rsa message");
  const signature = new Uint8Array(sign("sha256", message, pair.privateKey));

  for (const [name, p] of providers) {
    it(`${name} verifies a node:crypto signature`, async () => {
      const v = p.signature!("RS256")!;
      expect(v.sign).toBeUndefined();
      expect(v.generateKey).toBeUndefined();
      expect(await v.verify(spki, message, signature)).toBe(true);
      expect(await v.verify(spki, enc("other"), signature)).toBe(false);
      const bad = Uint8Array.from(signature);
      bad[100] ^= 1;
      expect(await v.verify(spki, message, bad)).toBe(false);
      expect(await v.verify(spki, message, signature.subarray(1))).toBe(false);
      expect(await v.verify(new Uint8Array(10), message, signature)).toBe(false);
      expect(await v.verify(spki.subarray(0, -1), message, signature)).toBe(false);
      // OpenSSL tolerates trailing bytes after the SPKI; the strict DER reader in noble does not.
      const trailing = await v.verify(new Uint8Array([...spki, 0]), message, signature);
      if (name === "noble") expect(trailing).toBe(false);
    });
  }

  it("rejects a non-RSA SPKI", async () => {
    const ec = new Uint8Array(generateKeyPairSync("ec", { namedCurve: "prime256v1" }).publicKey.export({ format: "der", type: "spki" }));
    for (const [, p] of providers) expect(await p.signature!("RS256")!.verify(ec, message, signature)).toBe(false);
  });

  it("rejects an EC SPKI with a DER ECDSA signature and an RSA-PSS SPKI under RS256", async () => {
    const ecPair = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
    const ecSpki = new Uint8Array(ecPair.publicKey.export({ format: "der", type: "spki" }));
    const ecSig = new Uint8Array(sign("sha256", message, ecPair.privateKey));
    const pss = generateKeyPairSync("rsa-pss", { modulusLength: 2048 });
    const pssSpki = new Uint8Array(pss.publicKey.export({ format: "der", type: "spki" }));
    const pssSig = new Uint8Array(sign("sha256", message, { key: pss.privateKey, padding: constants.RSA_PKCS1_PSS_PADDING }));
    for (const [name, p] of providers) {
      const v = p.signature!("RS256")!;
      expect(await v.verify(ecSpki, message, ecSig), `${name} ec`).toBe(false);
      expect(await v.verify(pssSpki, message, pssSig), `${name} pss`).toBe(false);
    }
  });
});

const nodeP = node();
const webP = webcrypto();
const DSA: SignatureAlg[] = ["ML-DSA-44", "ML-DSA-65", "ML-DSA-87"];
const KEMS: KemAlg[] = ["ML-KEM-768", "ML-KEM-1024"];

describe("provider support", () => {
  it("never offers X-Wing or hashes it does not know", () => {
    for (const [, p] of providers) {
      expect(p.kem?.("X-Wing")).toBeUndefined();
      expect(p.hash?.("SHA-3" as HashAlg)).toBeUndefined();
    }
  });

  it("noble implements no post-quantum algorithm", () => {
    for (const a of DSA) expect(noble().signature!(a)).toBeUndefined();
    expect(noble().kem).toBeUndefined();
  });
});

for (const alg of DSA) {
  describe.skipIf(!nodeP.signature!(alg) || !webP.signature!(alg))(`${alg} (node vs webcrypto)`, () => {
    const seed = bytes(32, 11);
    const message = enc("pq message");

    it("derives the same public key from a seed", async () => {
      const a = await nodeP.signature!(alg)!.generateKey!(seed);
      const b = await webP.signature!(alg)!.generateKey!(seed);
      expect(hexOf(a.publicKey)).toBe(hexOf(b.publicKey));
      expect(hexOf(a.privateKey)).toBe(hexOf(seed));
    });

    for (const [from, to] of [[nodeP, webP], [webP, nodeP], [nodeP, nodeP], [webP, webP]] as const) {
      it(`signs with ${from.name} and verifies with ${to.name}`, async () => {
        const key = await from.signature!(alg)!.generateKey!();
        const sig = await from.signature!(alg)!.sign!(key.privateKey, message);
        expect(await to.signature!(alg)!.verify(key.publicKey, message, sig)).toBe(true);
        expect(await to.signature!(alg)!.verify(key.publicKey, enc("x"), sig)).toBe(false);
        const bad = Uint8Array.from(sig);
        bad[5] ^= 1;
        expect(await to.signature!(alg)!.verify(key.publicKey, message, bad)).toBe(false);
        expect(await to.signature!(alg)!.verify(key.publicKey, message, new Uint8Array(3))).toBe(false);
        expect(await to.signature!(alg)!.verify(new Uint8Array(3), message, sig)).toBe(false);
      });
    }

    it("signs hedged: two signatures of one message differ", async () => {
      const s = nodeP.signature!(alg)!;
      const key = await s.generateKey!(seed);
      expect(hexOf(await s.sign!(key.privateKey, message))).not.toBe(hexOf(await s.sign!(key.privateKey, message)));
    });
  });
}

for (const alg of KEMS) {
  describe.skipIf(!nodeP.kem?.(alg) || !webP.kem?.(alg))(`${alg} (node vs webcrypto)`, () => {
    const seed = bytes(64, 13);

    it("derives the same public key from a seed", async () => {
      const a = await nodeP.kem!(alg)!.generateKey(seed);
      const b = await webP.kem!(alg)!.generateKey(seed);
      expect(hexOf(a.publicKey)).toBe(hexOf(b.publicKey));
      expect(a.publicKey).toHaveLength(nodeP.kem!(alg)!.publicKeyLength);
    });

    for (const [from, to] of [[nodeP, webP], [webP, nodeP]] as const) {
      it(`encapsulates with ${from.name} and decapsulates with ${to.name}`, async () => {
        const key = await to.kem!(alg)!.generateKey();
        const { sharedSecret, ciphertext } = await from.kem!(alg)!.encapsulate(key.publicKey);
        expect(sharedSecret).toHaveLength(32);
        expect(ciphertext).toHaveLength(from.kem!(alg)!.ciphertextLength);
        expect(hexOf(await to.kem!(alg)!.decapsulate(key.privateKey, ciphertext))).toBe(hexOf(sharedSecret));
        const tampered = Uint8Array.from(ciphertext);
        tampered[3] ^= 1;
        const other = await to.kem!(alg)!.decapsulate(key.privateKey, tampered);
        expect(hexOf(other)).not.toBe(hexOf(sharedSecret));
        const stranger = await to.kem!(alg)!.generateKey();
        expect(hexOf(await to.kem!(alg)!.decapsulate(stranger.privateKey, ciphertext))).not.toBe(hexOf(sharedSecret));
      });
    }
  });
}

const pqP = pqc();
const sha256Hex = (b: Uint8Array) => createHash("sha256").update(b).digest("hex");
const ones = (n: number) => new Uint8Array(n).fill(1);

// Public key hashes for the all-0x01 seed. ML-DSA and ML-KEM values were confirmed against node:crypto.
const DSA_KAT: Record<string, string> = {
  "ML-DSA-44": "bc7f72c940225e3998067ebef1d7cd2cad938de8f70b34c515a81d9efacac204",
  "ML-DSA-65": "83ee80fcbcaf4872ed023e55cb10d7a2b4f1336a182115ea9c000f7449a7a9b0",
  "ML-DSA-87": "ce2acc0495fd8ba20b7cafb87baba23e0c4285988a7c11a0b32defd26d7d35b1",
};
const KEM_KAT: Record<string, string> = {
  "ML-KEM-768": "e68d60857f9cb41f88c278ca430e472c6df5679fd5bac3ce872334293c5d0c42",
  "ML-KEM-1024": "05227acb49aefea81141d2bbc32ed84178283517d724ebc04d570ce84725f656",
  "X-Wing": "f37b99b2db732a7df55f61fa442606133b1aeea462df9f8225fb5c82674523db",
};

describe("pqc provider", () => {
  it("offers exactly the post-quantum algorithms", () => {
    expect(pqP.name).toBe("pqc");
    for (const a of DSA) expect(pqP.signature!(a)).toBeDefined();
    for (const a of [...KEMS, "X-Wing" as KemAlg]) expect(pqP.kem!(a)).toBeDefined();
    for (const a of ["ES256", "EdDSA", "RS256"] as SignatureAlg[]) expect(pqP.signature!(a)).toBeUndefined();
    expect(pqP.hash).toBeUndefined();
    expect(pqP.aead).toBeUndefined();
    expect(mlDsa().kem).toBeUndefined();
    expect(mlKem().signature).toBeUndefined();
    expect(xWing().kem!("ML-KEM-768")).toBeUndefined();
  });

  it("composes into a suite ahead of the built-in provider", () => {
    const suite = createCryptoSuite([pqP]);
    expect(suite.providerFor("signature", "ML-DSA-65")).toBe("pqc");
    expect(suite.providerFor("signature", "ES256")).toBe("noble");
    expect(suite.providerFor("kem", "X-Wing")).toBe("pqc");
  });

  for (const alg of DSA) {
    describe(alg, () => {
      const s = pqP.signature!(alg)!;
      const message = enc("pq message");
      const lengths = { "ML-DSA-44": [1312, 2420], "ML-DSA-65": [1952, 3309], "ML-DSA-87": [2592, 4627] }[alg]!;

      it("derives a fixed public key from the all-0x01 seed", async () => {
        const key = await s.generateKey!(ones(32));
        expect(sha256Hex(key.publicKey)).toBe(DSA_KAT[alg]);
        expect(key.publicKey).toHaveLength(lengths[0]!);
        expect(hexOf(key.privateKey)).toBe(hexOf(ones(32)));
      });

      it("signs, verifies, and rejects tampering and malformed input without throwing", async () => {
        const key = await s.generateKey!();
        const sig = await s.sign!(key.privateKey, message);
        expect(sig).toHaveLength(lengths[1]!);
        expect(await s.verify(key.publicKey, message, sig)).toBe(true);
        expect(await s.verify(key.publicKey, enc("other"), sig)).toBe(false);
        const bad = Uint8Array.from(sig);
        bad[7] ^= 1;
        expect(await s.verify(key.publicKey, message, bad)).toBe(false);
        expect(await s.verify(key.publicKey, message, sig.subarray(1))).toBe(false);
        expect(await s.verify(key.publicKey.subarray(1), message, sig)).toBe(false);
        expect(await s.verify(new Uint8Array(0), message, new Uint8Array(0))).toBe(false);
        expect(await s.verify(new Uint8Array(key.publicKey.length), message, sig)).toBe(false);
        expect(() => s.sign!(new Uint8Array(31), message)).toThrow(/seed/);
        expect(() => s.generateKey!(new Uint8Array(5))).toThrow(/seed/);
      });

      it("signs hedged and reuses the expanded key across calls", async () => {
        const key = await s.generateKey!(ones(32));
        const a = await s.sign!(key.privateKey, message);
        const b = await s.sign!(key.privateKey, message);
        expect(hexOf(a)).not.toBe(hexOf(b));
        expect(await s.verify(key.publicKey, message, a)).toBe(true);
        expect(await s.verify(key.publicKey, message, b)).toBe(true);
      });

      describe.skipIf(!nodeP.signature!(alg))("against node", () => {
        const n = () => nodeP.signature!(alg)!;
        it("derives the same public key", async () => {
          expect(hexOf((await n().generateKey!(ones(32))).publicKey)).toBe(hexOf((await s.generateKey!(ones(32))).publicKey));
        });
        it("signs for node and verifies node signatures", async () => {
          const key = await s.generateKey!();
          expect(await n().verify(key.publicKey, message, await s.sign!(key.privateKey, message))).toBe(true);
          const nk = await n().generateKey!();
          expect(await s.verify(nk.publicKey, message, await n().sign!(nk.privateKey, message))).toBe(true);
          const bad = Uint8Array.from(await s.sign!(key.privateKey, message));
          bad[9] ^= 1;
          expect(await n().verify(key.publicKey, message, bad)).toBe(false);
        });
      });

      describe.skipIf(!webP.signature!(alg))("against webcrypto", () => {
        const w = () => webP.signature!(alg)!;
        it("derives the same public key", async () => {
          expect(hexOf((await w().generateKey!(ones(32))).publicKey)).toBe(hexOf((await s.generateKey!(ones(32))).publicKey));
        });
        it("signs for webcrypto and verifies webcrypto signatures", async () => {
          const key = await s.generateKey!();
          expect(await w().verify(key.publicKey, message, await s.sign!(key.privateKey, message))).toBe(true);
          const wk = await w().generateKey!();
          expect(await s.verify(wk.publicKey, message, await w().sign!(wk.privateKey, message))).toBe(true);
        });
      });
    });
  }

  for (const alg of [...KEMS, "X-Wing" as KemAlg]) {
    describe(alg, () => {
      const k = pqP.kem!(alg)!;
      const sizes = { "ML-KEM-768": [1184, 1088, 64], "ML-KEM-1024": [1568, 1568, 64], "X-Wing": [1216, 1120, 32] }[alg]!;

      it("reports the standard sizes", () => {
        expect([k.publicKeyLength, k.ciphertextLength, k.seedLength]).toEqual(sizes);
      });

      it("derives a fixed public key from the all-0x01 seed", async () => {
        const key = await k.generateKey(ones(k.seedLength));
        expect(sha256Hex(key.publicKey)).toBe(KEM_KAT[alg]);
        expect(key.publicKey).toHaveLength(k.publicKeyLength);
      });

      it("round trips and rejects implicitly on a tampered ciphertext or wrong key", async () => {
        const key = await k.generateKey();
        const { sharedSecret, ciphertext } = await k.encapsulate(key.publicKey);
        expect(sharedSecret).toHaveLength(32);
        expect(ciphertext).toHaveLength(k.ciphertextLength);
        expect(hexOf(await k.decapsulate(key.privateKey, ciphertext))).toBe(hexOf(sharedSecret));
        const tampered = Uint8Array.from(ciphertext);
        tampered[3] ^= 1;
        const rejected = await k.decapsulate(key.privateKey, tampered);
        expect(rejected).toHaveLength(32);
        expect(hexOf(rejected)).not.toBe(hexOf(sharedSecret));
        const stranger = await k.generateKey();
        expect(hexOf(await k.decapsulate(stranger.privateKey, ciphertext))).not.toBe(hexOf(sharedSecret));
      });

      it("validates lengths", async () => {
        const key = await k.generateKey(ones(k.seedLength));
        expect(() => k.generateKey(new Uint8Array(3))).toThrow(/seed/);
        expect(() => k.encapsulate(key.publicKey.subarray(1))).toThrow(/public key/);
        const { ciphertext } = await k.encapsulate(key.publicKey);
        expect(() => k.decapsulate(key.privateKey, ciphertext.subarray(1))).toThrow(/ciphertext/);
        expect(() => k.decapsulate(key.privateKey.subarray(1), ciphertext)).toThrow(/seed/);
      });

      if (alg !== "X-Wing") {
        const other = (p: CryptoProvider) => p.kem?.(alg);
        for (const p of [nodeP, webP]) {
          describe.skipIf(!other(p))(`against ${p.name}`, () => {
            it("derives the same public key", async () => {
              const seed = bytes(64, 13);
              expect(hexOf((await other(p)!.generateKey(seed)).publicKey)).toBe(hexOf((await k.generateKey(seed)).publicKey));
            });
            it("interoperates in both directions", async () => {
              const mine = await k.generateKey();
              const a = await other(p)!.encapsulate(mine.publicKey);
              expect(hexOf(await k.decapsulate(mine.privateKey, a.ciphertext))).toBe(hexOf(a.sharedSecret));
              const theirs = await other(p)!.generateKey();
              const b = await k.encapsulate(theirs.publicKey);
              expect(hexOf(await other(p)!.decapsulate(theirs.privateKey, b.ciphertext))).toBe(hexOf(b.sharedSecret));
            });
          });
        }
      }
    });
  }
});

describe("createCryptoSuite", () => {
  const stub = (name: string, marker: number): CryptoProvider => ({
    name,
    hash: (alg) => (alg === "SHA-256" ? { digest: () => Uint8Array.of(marker), hmac: () => Uint8Array.of(marker), hkdf: () => Uint8Array.of(marker) } : undefined),
  });

  it("tries the given providers in order, then the built-in one", async () => {
    const suite = createCryptoSuite([stub("first", 1), stub("second", 2)]);
    expect(suite.providerFor("hash", "SHA-256")).toBe("first");
    expect(await suite.hash("SHA-256").digest(new Uint8Array(0))).toEqual(Uint8Array.of(1));
    expect(suite.providerFor("hash", "SHA-512")).toBe("noble");
    expect(suite.providerFor("aead", "A256GCM")).toBe("noble");
    expect(suite.providerFor("signature", "RS256")).toBe("noble");
    expect(suite.providers.map((p) => p.name)).toEqual(["first", "second", "noble"]);
  });

  it("caches resolved lookups", () => {
    let calls = 0;
    const counting: CryptoProvider = { name: "counting", hash: (alg) => (calls++, alg === "SHA-1" ? stub("x", 0).hash!("SHA-256") : undefined) };
    const suite = createCryptoSuite([counting]);
    expect(suite.hash("SHA-256")).toBe(suite.hash("SHA-256"));
    suite.hash("SHA-256");
    suite.supports("hash", "SHA-256");
    expect(calls).toBe(1);
  });

  it("throws UnsupportedAlgorithm naming the algorithm and the import that supplies it", () => {
    const suite = createCryptoSuite();
    expect(suite.supports("signature", "ML-DSA-65")).toBe(false);
    expect(suite.providerFor("kem", "ML-KEM-768")).toBeUndefined();
    let error: unknown;
    try {
      suite.signature("ML-DSA-65");
    } catch (err) {
      error = err;
    }
    expect(error).toBeInstanceOf(AuthError);
    const e = error as AuthError;
    expect(e.code).toBe("UnsupportedAlgorithm");
    expect(e.status).toBe(500);
    expect(e.message).toContain("ML-DSA-65");
    expect(e.message).toContain("@krate/auth/pqc");
    expect(e.message).toContain("@krate/auth/crypto/node");
    expect(e.message).toContain("@krate/auth/crypto/webcrypto");
    expect(() => suite.kem("X-Wing")).toThrow(/X-Wing/);
  });

  it("serves post-quantum algorithms from a provider that has them", () => {
    const suite = createCryptoSuite([node()]);
    const supported = nodeP.signature!("ML-DSA-65") !== undefined;
    expect(suite.supports("signature", "ML-DSA-65")).toBe(supported);
    expect(suite.supports("signature", "ES256")).toBe(true);
    expect(suite.providerFor("signature", "ES256")).toBe("node");
  });

  it("draws random bytes from the first provider that has them, else the platform", () => {
    let used = 0;
    const rng: CryptoProvider = { name: "rng", randomBytes: (n) => (used++, new Uint8Array(n).fill(7)) };
    expect(createCryptoSuite([stub("a", 1), rng]).randomBytes(4)).toEqual(new Uint8Array(4).fill(7));
    expect(used).toBe(1);
    const plain = createCryptoSuite().randomBytes(32);
    expect(plain).toHaveLength(32);
    expect(createCryptoSuite().randomBytes(32)).not.toEqual(plain);
  });

  it("makes every built-in method async and never imports noble statically", async () => {
    const suite = createCryptoSuite();
    expect(suite.hash("SHA-256").digest(enc("x"))).toBeInstanceOf(Promise);
    expect(suite.aead("A256GCM").seal(bytes(32), bytes(12), enc("x"))).toBeInstanceOf(Promise);
    expect(suite.signature("EdDSA").verify(bytes(32), enc("x"), bytes(64))).toBeInstanceOf(Promise);
    expect(suite.signature("RS256").sign).toBeUndefined();
    const source = readFileSync(new URL("./suite.ts", import.meta.url), "utf8");
    expect(source).not.toMatch(/^import[^\n]*noble/m);
    expect(source).toMatch(/import\("\.\/noble\.js"\)/);
  });
});

describe("test harness", () => {
  it("injects the provider named by KRATE_AUTH_TEST_CRYPTO", () => {
    const expected = process.env.KRATE_AUTH_TEST_CRYPTO || "noble";
    expect(makeAuth().config().crypto.providerFor("hash", "SHA-256")).toBe(expected);
    expect(testSuite.providerFor("aead", "A256GCM")).toBe(expected);
  });
});
