import type {
  Aead,
  CryptoProvider,
  Hash,
  HashAlg,
  Kem,
  KemAlg,
  KeyPair,
  SignatureAlg,
  SignatureScheme,
} from "./types.js";

// The ML-DSA / ML-KEM members are newer than the lib typings, so the PQ surface is typed loosely.
interface PqSubtle {
  encapsulateBits(alg: { name: string }, key: CryptoKey): Promise<{ sharedKey: ArrayBuffer | Uint8Array; ciphertext: ArrayBuffer | Uint8Array }>;
  decapsulateBits(alg: { name: string }, key: CryptoKey, ciphertext: Uint8Array): Promise<ArrayBuffer | Uint8Array>;
  getPublicKey?(key: CryptoKey, usages: string[]): Promise<CryptoKey>;
}

type SupportsFn = (operation: string, algorithm: unknown, extra?: unknown) => boolean;

const HASH_NAMES: Record<HashAlg, string> = { "SHA-1": "SHA-1", "SHA-256": "SHA-256", "SHA-384": "SHA-384", "SHA-512": "SHA-512" };

const bytes = (b: ArrayBuffer | Uint8Array): Uint8Array => (b instanceof Uint8Array ? new Uint8Array(b.buffer, b.byteOffset, b.byteLength) : new Uint8Array(b));
// Copies into a fresh ArrayBuffer-backed view, which is what BufferSource typings want.
const buf = (b: Uint8Array): Uint8Array<ArrayBuffer> => new Uint8Array(b);

function join(...parts: Uint8Array[]): Uint8Array {
  let total = 0;
  for (const p of parts) total += p.length;
  const out = new Uint8Array(total);
  let offset = 0;
  for (const p of parts) {
    out.set(p, offset);
    offset += p.length;
  }
  return out;
}

function fromB64u(input: string): Uint8Array {
  const b64 = input.replace(/-/g, "+").replace(/_/g, "/");
  const bin = atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4));
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

function toB64u(input: Uint8Array): string {
  let bin = "";
  for (const b of input) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function boundedCache<T>() {
  const map = new Map<string, T>();
  return (key: string, make: () => T): T => {
    const hit = map.get(key);
    if (hit !== undefined) return hit;
    const made = make();
    if (map.size >= 64) map.delete(map.keys().next().value as string);
    map.set(key, made);
    return made;
  };
}

// Newer usages such as encapsulateBits are missing from the lib typings.
const usages = (list: string[]): KeyUsage[] => list as unknown as KeyUsage[];

const keyId = (alg: string, b: Uint8Array): string => `${alg}:${toB64u(b)}`;

function makeHash(subtle: SubtleCrypto, name: string): Hash {
  const hmacKey = (key: Uint8Array) =>
    // An empty HMAC key is zero-padded to the block size, so a single zero byte is equivalent.
    subtle.importKey("raw", buf(key.length === 0 ? new Uint8Array(1) : key), { name: "HMAC", hash: name }, false, ["sign"]);
  return {
    digest: async (data) => bytes(await subtle.digest(name, buf(data))),
    hmac: async (key, data) => bytes(await subtle.sign("HMAC", await hmacKey(key), buf(data))),
    hkdf: async (ikm, salt, info, length) => {
      const key = await subtle.importKey("raw", buf(ikm), "HKDF", false, ["deriveBits"]);
      return bytes(await subtle.deriveBits({ name: "HKDF", hash: name, salt: buf(salt), info: buf(info) }, key, length * 8));
    },
  };
}

function makeAead(subtle: SubtleCrypto): Aead {
  const importKey = (key: Uint8Array, usage: "encrypt" | "decrypt") => subtle.importKey("raw", buf(key), "AES-GCM", false, [usage]);
  const params = (nonce: Uint8Array, aad?: Uint8Array): AesGcmParams => ({ name: "AES-GCM", iv: buf(nonce), additionalData: aad ? buf(aad) : undefined, tagLength: 128 });
  return {
    keyLength: 32,
    nonceLength: 12,
    seal: async (key, nonce, plaintext, aad) => bytes(await subtle.encrypt(params(nonce, aad), await importKey(key, "encrypt"), buf(plaintext))),
    open: async (key, nonce, sealed, aad) => bytes(await subtle.decrypt(params(nonce, aad), await importKey(key, "decrypt"), buf(sealed))),
  };
}

const EC_PKCS8_PREFIX = Uint8Array.from([
  0x30, 0x41, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07,
  0x04, 0x27, 0x30, 0x25, 0x02, 0x01, 0x01, 0x04, 0x20,
]);
const ED_PKCS8_PREFIX = Uint8Array.from([0x30, 0x2E, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2B, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20]);

function makeEs256(subtle: SubtleCrypto): SignatureScheme {
  const alg = { name: "ECDSA", namedCurve: "P-256" };
  const pubs = boundedCache<Promise<CryptoKey>>();
  const privs = boundedCache<Promise<CryptoKey>>();
  const pkcs8 = (d: Uint8Array) => {
    if (d.length !== 32) throw new Error("ES256 private key must be 32 bytes");
    return join(EC_PKCS8_PREFIX, d);
  };
  return {
    async generateKey(seed?: Uint8Array): Promise<KeyPair> {
      let jwk: JsonWebKey;
      if (seed) {
        const key = await subtle.importKey("pkcs8", buf(pkcs8(seed)), alg, true, ["sign"]);
        jwk = await subtle.exportKey("jwk", key);
      } else {
        const pair = await subtle.generateKey(alg, true, ["sign", "verify"]);
        jwk = await subtle.exportKey("jwk", pair.privateKey);
      }
      return { privateKey: fromB64u(jwk.d!), publicKey: join(Uint8Array.of(4), fromB64u(jwk.x!), fromB64u(jwk.y!)) };
    },
    async sign(privateKey, message) {
      const key = await privs(keyId("ES256", privateKey), () => subtle.importKey("pkcs8", buf(pkcs8(privateKey)), alg, false, ["sign"]));
      return bytes(await subtle.sign({ name: "ECDSA", hash: "SHA-256" }, key, buf(message)));
    },
    async verify(publicKey, message, signature) {
      if (signature.length !== 64) return false;
      try {
        const key = await pubs(keyId("ES256", publicKey), () => subtle.importKey("raw", buf(publicKey), alg, false, ["verify"]));
        return await subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, buf(signature), buf(message));
      } catch {
        return false;
      }
    },
  };
}

function makeEdDsa(subtle: SubtleCrypto): SignatureScheme {
  const pubs = boundedCache<Promise<CryptoKey>>();
  const privs = boundedCache<Promise<CryptoKey>>();
  const pkcs8 = (seed: Uint8Array) => {
    if (seed.length !== 32) throw new Error("EdDSA seed must be 32 bytes");
    return join(ED_PKCS8_PREFIX, seed);
  };
  return {
    async generateKey(seed?: Uint8Array): Promise<KeyPair> {
      let jwk: JsonWebKey;
      if (seed) {
        const key = await subtle.importKey("pkcs8", buf(pkcs8(seed)), "Ed25519", true, ["sign"]);
        jwk = await subtle.exportKey("jwk", key);
      } else {
        const pair = (await subtle.generateKey("Ed25519", true, ["sign", "verify"])) as CryptoKeyPair;
        jwk = await subtle.exportKey("jwk", pair.privateKey);
      }
      return { privateKey: fromB64u(jwk.d!), publicKey: fromB64u(jwk.x!) };
    },
    async sign(privateKey, message) {
      const key = await privs(keyId("EdDSA", privateKey), () => subtle.importKey("pkcs8", buf(pkcs8(privateKey)), "Ed25519", false, ["sign"]));
      return bytes(await subtle.sign("Ed25519", key, buf(message)));
    },
    async verify(publicKey, message, signature) {
      try {
        const key = await pubs(keyId("EdDSA", publicKey), () => subtle.importKey("raw", buf(publicKey), "Ed25519", false, ["verify"]));
        return await subtle.verify("Ed25519", key, buf(signature), buf(message));
      } catch {
        return false;
      }
    },
  };
}

function makeRs256(subtle: SubtleCrypto): SignatureScheme {
  const pubs = boundedCache<Promise<CryptoKey>>();
  return {
    async verify(publicKey, message, signature) {
      try {
        const key = await pubs(keyId("RS256", publicKey), () => subtle.importKey("spki", buf(publicKey), { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["verify"]));
        return await subtle.verify("RSASSA-PKCS1-v1_5", key, buf(signature), buf(message));
      } catch {
        return false;
      }
    },
  };
}

const DSA_SEED = 32;
const KEM_SEED = 64;
const KEM_SIZES: Record<string, { pub: number; ct: number }> = { "ML-KEM-768": { pub: 1184, ct: 1088 }, "ML-KEM-1024": { pub: 1568, ct: 1568 } };

async function derivePublic(subtle: SubtleCrypto & Partial<PqSubtle>, name: string, seed: Uint8Array, usage: string): Promise<Uint8Array> {
  const key = await subtle.importKey("raw-seed" as "raw", buf(seed), { name }, true, usages([usage === "verify" ? "sign" : "decapsulateBits"]));
  if (subtle.getPublicKey) {
    const pub = await subtle.getPublicKey(key, [usage]);
    return bytes(await subtle.exportKey("raw-public" as "raw", pub));
  }
  const jwk = (await subtle.exportKey("jwk", key)) as JsonWebKey & { pub?: string };
  if (typeof jwk.pub !== "string") throw new Error(`this runtime cannot derive an ${name} public key from a seed`);
  return fromB64u(jwk.pub);
}

function makeMlDsa(subtle: SubtleCrypto, name: string): SignatureScheme {
  const pubs = boundedCache<Promise<CryptoKey>>();
  const privs = boundedCache<Promise<CryptoKey>>();
  const check = (seed: Uint8Array) => {
    if (seed.length !== DSA_SEED) throw new Error(`${name} seed must be ${DSA_SEED} bytes`);
    return seed;
  };
  return {
    async generateKey(seed?: Uint8Array): Promise<KeyPair> {
      if (seed) return { privateKey: Uint8Array.from(check(seed)), publicKey: await derivePublic(subtle, name, seed, "verify") };
      const pair = (await subtle.generateKey({ name }, true, ["sign", "verify"])) as CryptoKeyPair;
      return {
        privateKey: bytes(await subtle.exportKey("raw-seed" as "raw", pair.privateKey)),
        publicKey: bytes(await subtle.exportKey("raw-public" as "raw", pair.publicKey)),
      };
    },
    async sign(privateKey, message) {
      const key = await privs(keyId(name, privateKey), () => subtle.importKey("raw-seed" as "raw", buf(check(privateKey)), { name }, false, ["sign"]));
      return bytes(await subtle.sign({ name }, key, buf(message)));
    },
    async verify(publicKey, message, signature) {
      try {
        const key = await pubs(keyId(name, publicKey), () => subtle.importKey("raw-public" as "raw", buf(publicKey), { name }, false, ["verify"]));
        return await subtle.verify({ name }, key, buf(signature), buf(message));
      } catch {
        return false;
      }
    },
  };
}

function makeMlKem(subtle: SubtleCrypto, name: string): Kem {
  const pq = subtle as unknown as PqSubtle;
  const sizes = KEM_SIZES[name]!;
  const pubs = boundedCache<Promise<CryptoKey>>();
  const privs = boundedCache<Promise<CryptoKey>>();
  const check = (seed: Uint8Array) => {
    if (seed.length !== KEM_SEED) throw new Error(`${name} seed must be ${KEM_SEED} bytes`);
    return seed;
  };
  return {
    publicKeyLength: sizes.pub,
    ciphertextLength: sizes.ct,
    seedLength: KEM_SEED,
    async generateKey(seed?: Uint8Array): Promise<KeyPair> {
      if (seed) return { privateKey: Uint8Array.from(check(seed)), publicKey: await derivePublic(subtle, name, seed, "encapsulateBits") };
      const pair = (await subtle.generateKey({ name }, true, usages(["encapsulateBits", "decapsulateBits"]))) as CryptoKeyPair;
      return {
        privateKey: bytes(await subtle.exportKey("raw-seed" as "raw", pair.privateKey)),
        publicKey: bytes(await subtle.exportKey("raw-public" as "raw", pair.publicKey)),
      };
    },
    async encapsulate(publicKey) {
      const key = await pubs(keyId(name, publicKey), () => subtle.importKey("raw-public" as "raw", buf(publicKey), { name }, false, usages(["encapsulateBits"])));
      const out = await pq.encapsulateBits({ name }, key);
      return { sharedSecret: bytes(out.sharedKey), ciphertext: bytes(out.ciphertext) };
    },
    async decapsulate(privateKey, ciphertext) {
      if (ciphertext.length !== sizes.ct) throw new Error(`ciphertext must be ${sizes.ct} bytes`);
      const key = await privs(keyId(name, privateKey), () => subtle.importKey("raw-seed" as "raw", buf(check(privateKey)), { name }, false, usages(["decapsulateBits"])));
      return bytes(await pq.decapsulateBits({ name }, key, buf(ciphertext)));
    },
  };
}

function supportsFn(): SupportsFn | undefined {
  const ctor = (globalThis as { SubtleCrypto?: { supports?: SupportsFn } }).SubtleCrypto;
  return typeof ctor?.supports === "function" ? ctor.supports.bind(ctor) : undefined;
}

function can(supports: SupportsFn | undefined, operation: string, algorithm: string): boolean {
  if (!supports) return false;
  try {
    return supports(operation, algorithm) === true;
  } catch {
    return false;
  }
}

/** A provider backed by `globalThis.crypto.subtle`. It needs no node: imports, so it runs on Workers and Deno. */
export function webcrypto(): CryptoProvider {
  const subtle = globalThis.crypto.subtle;
  const supports = supportsFn();
  // Ed25519 is assumed present unless `supports` says otherwise.
  const hasEd = supports ? can(supports, "verify", "Ed25519") : true;
  const dsa = (name: string) => can(supports, "verify", name) && can(supports, "sign", name) && can(supports, "importKey", name);
  const kem = (name: string) => can(supports, "encapsulateBits", name) && can(supports, "decapsulateBits", name) && can(supports, "importKey", name);
  const hashes = new Map<HashAlg, Hash>();
  const signatures = new Map<SignatureAlg, SignatureScheme>();
  const kems = new Map<KemAlg, Kem>();
  const aead = makeAead(subtle);
  return {
    name: "webcrypto",
    randomBytes(length) {
      const out = new Uint8Array(length);
      globalThis.crypto.getRandomValues(out);
      return out;
    },
    hash(alg) {
      const name = HASH_NAMES[alg];
      if (!name) return undefined;
      let h = hashes.get(alg);
      if (!h) hashes.set(alg, (h = makeHash(subtle, name)));
      return h;
    },
    aead: (alg) => (alg === "A256GCM" ? aead : undefined),
    signature(alg) {
      let s = signatures.get(alg);
      if (s) return s;
      if (alg === "ES256") s = makeEs256(subtle);
      else if (alg === "EdDSA" && hasEd) s = makeEdDsa(subtle);
      else if (alg === "RS256") s = makeRs256(subtle);
      else if ((alg === "ML-DSA-44" || alg === "ML-DSA-65" || alg === "ML-DSA-87") && dsa(alg)) s = makeMlDsa(subtle, alg);
      if (s) signatures.set(alg, s);
      return s;
    },
    kem(alg) {
      if (!(alg in KEM_SIZES) || !kem(alg)) return undefined;
      let k = kems.get(alg);
      if (!k) kems.set(alg, (k = makeMlKem(subtle, alg)));
      return k;
    },
  };
}
