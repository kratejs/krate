import {
  createCipheriv,
  createDecipheriv,
  createECDH,
  createHash,
  createHmac,
  createPrivateKey,
  createPublicKey,
  generateKeyPairSync,
  hkdfSync,
  randomFillSync,
  sign,
  verify,
  type KeyObject,
} from "node:crypto";
import * as nodeCrypto from "node:crypto";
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

const HASH_NAMES: Record<HashAlg, string> = { "SHA-1": "sha1", "SHA-256": "sha256", "SHA-384": "sha384", "SHA-512": "sha512" };

const u8 = (b: Uint8Array): Uint8Array => new Uint8Array(b.buffer, b.byteOffset, b.byteLength);

function nodeHash(name: string): Hash {
  return {
    digest: (data) => u8(createHash(name).update(data).digest()),
    hmac: (key, data) => u8(createHmac(name, key).update(data).digest()),
    hkdf: (ikm, salt, info, length) => new Uint8Array(hkdfSync(name, ikm, salt, info, length)),
  };
}

const a256gcm: Aead = {
  keyLength: 32,
  nonceLength: 12,
  seal(key, nonce, plaintext, aad) {
    const cipher = createCipheriv("aes-256-gcm", key, nonce, { authTagLength: 16 });
    if (aad) cipher.setAAD(aad);
    const body = cipher.update(plaintext);
    const rest = cipher.final();
    const tag = cipher.getAuthTag();
    const out = new Uint8Array(body.length + rest.length + tag.length);
    out.set(body, 0);
    out.set(rest, body.length);
    out.set(tag, body.length + rest.length);
    return out;
  },
  open(key, nonce, sealed, aad) {
    if (sealed.length < 16) throw new Error("sealed data is too short");
    const decipher = createDecipheriv("aes-256-gcm", key, nonce, { authTagLength: 16 });
    if (aad) decipher.setAAD(aad);
    decipher.setAuthTag(sealed.subarray(-16));
    const body = decipher.update(sealed.subarray(0, -16));
    const rest = decipher.final();
    const out = new Uint8Array(body.length + rest.length);
    out.set(body, 0);
    out.set(rest, body.length);
    return out;
  },
};

const BOUNDED = 64;

/** A small insertion-ordered cache of imported keys. */
function keyCache() {
  const map = new Map<string, KeyObject>();
  return (key: string, make: () => KeyObject): KeyObject => {
    const hit = map.get(key);
    if (hit) return hit;
    const made = make();
    if (map.size >= BOUNDED) map.delete(map.keys().next().value as string);
    map.set(key, made);
    return made;
  };
}

function cacheKey(alg: string, bytes: Uint8Array): string {
  return `${alg}:${Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64")}`;
}

function derLength(n: number): number[] {
  if (n < 0x80) return [n];
  if (n < 0x100) return [0x81, n];
  return [0x82, n >> 8, n & 0xFF];
}

function der(tag: number, ...parts: Uint8Array[]): Uint8Array {
  let total = 0;
  for (const p of parts) total += p.length;
  const header = [tag, ...derLength(total)];
  const out = new Uint8Array(header.length + total);
  out.set(header, 0);
  let offset = header.length;
  for (const p of parts) {
    out.set(p, offset);
    offset += p.length;
  }
  return out;
}

function joinBytes(a: Uint8Array, b: Uint8Array): Uint8Array {
  const out = new Uint8Array(a.length + b.length);
  out.set(a, 0);
  out.set(b, a.length);
  return out;
}

function b64u(bytes: Uint8Array): string {
  return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64url");
}

function es256Public(publicKey: Uint8Array): KeyObject {
  if (publicKey.length !== 65 || publicKey[0] !== 4) throw new Error("ES256 public key must be an uncompressed point");
  return createPublicKey({
    key: { kty: "EC", crv: "P-256", x: b64u(publicKey.subarray(1, 33)), y: b64u(publicKey.subarray(33)) },
    format: "jwk",
  });
}

function es256Private(privateKey: Uint8Array): KeyObject {
  const ecdh = createECDH("prime256v1");
  ecdh.setPrivateKey(privateKey);
  const point = ecdh.getPublicKey();
  return createPrivateKey({
    key: { kty: "EC", crv: "P-256", d: b64u(privateKey), x: b64u(point.subarray(1, 33)), y: b64u(point.subarray(33)) },
    format: "jwk",
  });
}

function makeEs256(): SignatureScheme {
  const pubs = keyCache();
  const privs = keyCache();
  return {
    generateKey(seed?: Uint8Array): KeyPair {
      const ecdh = createECDH("prime256v1");
      if (seed) {
        if (seed.length !== 32) throw new Error("ES256 seed must be 32 bytes");
        ecdh.setPrivateKey(seed);
      } else {
        ecdh.generateKeys();
      }
      return { privateKey: u8(ecdh.getPrivateKey()), publicKey: u8(ecdh.getPublicKey()) };
    },
    sign(privateKey, message) {
      const key = privs(cacheKey("ES256", privateKey), () => es256Private(privateKey));
      return u8(sign("sha256", message, { key, dsaEncoding: "ieee-p1363" }));
    },
    verify(publicKey, message, signature) {
      if (signature.length !== 64) return false;
      try {
        const key = pubs(cacheKey("ES256", publicKey), () => es256Public(publicKey));
        return verify("sha256", message, { key, dsaEncoding: "ieee-p1363" }, signature);
      } catch {
        return false;
      }
    },
  };
}

const ED_PKCS8 = Uint8Array.from([0x30, 0x2E, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2B, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20]);
const ED_SPKI = Uint8Array.from([0x30, 0x2A, 0x30, 0x05, 0x06, 0x03, 0x2B, 0x65, 0x70, 0x03, 0x21, 0x00]);

function makeEdDsa(): SignatureScheme {
  const pubs = keyCache();
  const privs = keyCache();
  const privateOf = (seed: Uint8Array) => privs(cacheKey("EdDSA", seed), () => createPrivateKey({ key: Buffer.from(joinBytes(ED_PKCS8, seed)), format: "der", type: "pkcs8" }));
  const tail = (k: KeyObject, kind: "pkcs8" | "spki", n: number): Uint8Array => {
    const out = k.export({ format: "der", type: kind });
    return u8(out.subarray(out.length - n));
  };
  return {
    generateKey(seed?: Uint8Array): KeyPair {
      if (seed) {
        if (seed.length !== 32) throw new Error("EdDSA seed must be 32 bytes");
        return { privateKey: Uint8Array.from(seed), publicKey: tail(createPublicKey(privateOf(seed)), "spki", 32) };
      }
      const pair = generateKeyPairSync("ed25519");
      return { privateKey: tail(pair.privateKey, "pkcs8", 32), publicKey: tail(pair.publicKey, "spki", 32) };
    },
    sign: (privateKey, message) => u8(sign(null, message, privateOf(privateKey))),
    verify(publicKey, message, signature) {
      if (publicKey.length !== 32 || signature.length !== 64) return false;
      try {
        const key = pubs(cacheKey("EdDSA", publicKey), () => createPublicKey({ key: Buffer.from(joinBytes(ED_SPKI, publicKey)), format: "der", type: "spki" }));
        return verify(null, message, key, signature);
      } catch {
        return false;
      }
    },
  };
}

function makeRs256(): SignatureScheme {
  const pubs = keyCache();
  return {
    verify(publicKey, message, signature) {
      try {
        const key = pubs(cacheKey("RS256", publicKey), () => createPublicKey({ key: Buffer.from(publicKey), format: "der", type: "spki" }));
        if (key.asymmetricKeyType !== "rsa") return false;
        return verify("sha256", message, key, signature);
      } catch {
        return false;
      }
    },
  };
}

// FIPS 204 / FIPS 203 key containers (RFC 9881, RFC 9935). Seed-only PKCS#8 and plain SPKI.
const DSA_PARAMS: Record<string, { oid: number; pub: number }> = {
  "ML-DSA-44": { oid: 0x11, pub: 1312 },
  "ML-DSA-65": { oid: 0x12, pub: 1952 },
  "ML-DSA-87": { oid: 0x13, pub: 2592 },
};
const KEM_PARAMS: Record<string, { oid: number; pub: number; ct: number }> = {
  "ML-KEM-768": { oid: 0x02, pub: 1184, ct: 1088 },
  "ML-KEM-1024": { oid: 0x03, pub: 1568, ct: 1568 },
};

function oidFor(family: 3 | 4, last: number): Uint8Array {
  return Uint8Array.from([0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, family, last]);
}

function algId(family: 3 | 4, last: number): Uint8Array {
  return der(0x30, oidFor(family, last));
}

/** PKCS#8 with the seed-only CHOICE: PrivateKeyInfo { 0, AlgorithmIdentifier, OCTET STRING { [0] seed } }. */
function seedPkcs8(family: 3 | 4, last: number, seed: Uint8Array): Uint8Array {
  return der(0x30, Uint8Array.of(0x02, 0x01, 0x00), algId(family, last), der(0x04, der(0x80, seed)));
}

function plainSpki(family: 3 | 4, last: number, pub: Uint8Array): Uint8Array {
  return der(0x30, algId(family, last), der(0x03, Uint8Array.of(0), pub));
}

function pqKeys(family: 3 | 4, nodeName: string, last: number, pubLength: number, seedLength: number) {
  const privs = keyCache();
  const pubs = keyCache();
  const privateOf = (seed: Uint8Array) => {
    if (seed.length !== seedLength) throw new Error(`seed must be ${seedLength} bytes`);
    return privs(cacheKey(nodeName, seed), () => createPrivateKey({ key: Buffer.from(seedPkcs8(family, last, seed)), format: "der", type: "pkcs8" }));
  };
  const publicOf = (pub: Uint8Array) => {
    if (pub.length !== pubLength) throw new Error(`public key must be ${pubLength} bytes`);
    return pubs(cacheKey(nodeName, pub), () => createPublicKey({ key: Buffer.from(plainSpki(family, last, pub)), format: "der", type: "spki" }));
  };
  const rawPublic = (k: KeyObject): Uint8Array => {
    const out = k.export({ format: "der", type: "spki" });
    return u8(out.subarray(out.length - pubLength));
  };
  const keyPair = (seed?: Uint8Array): KeyPair => {
    if (seed) return { privateKey: Uint8Array.from(seed), publicKey: rawPublic(createPublicKey(privateOf(seed))) };
    const pair = generateKeyPairSync(nodeName as "ml-dsa-44");
    const p8 = pair.privateKey.export({ format: "der", type: "pkcs8" });
    return { privateKey: u8(p8.subarray(p8.length - seedLength)), publicKey: rawPublic(pair.publicKey) };
  };
  return { privateOf, publicOf, keyPair };
}

function makeMlDsa(alg: string): SignatureScheme {
  const p = DSA_PARAMS[alg]!;
  const keys = pqKeys(3, alg.toLowerCase(), p.oid, p.pub, 32);
  return {
    generateKey: (seed) => keys.keyPair(seed),
    sign: (privateKey, message) => u8(sign(null, message, keys.privateOf(privateKey))),
    verify(publicKey, message, signature) {
      try {
        return verify(null, message, keys.publicOf(publicKey), signature);
      } catch {
        return false;
      }
    },
  };
}

function makeMlKem(alg: string): Kem {
  const p = KEM_PARAMS[alg]!;
  const keys = pqKeys(4, alg.toLowerCase(), p.oid, p.pub, 64);
  return {
    publicKeyLength: p.pub,
    ciphertextLength: p.ct,
    seedLength: 64,
    generateKey: (seed) => keys.keyPair(seed),
    encapsulate(publicKey) {
      const { sharedKey, ciphertext } = nodeCrypto.encapsulate(keys.publicOf(publicKey));
      return { sharedSecret: u8(sharedKey), ciphertext: u8(ciphertext) };
    },
    decapsulate(privateKey, ciphertext) {
      if (ciphertext.length !== p.ct) throw new Error(`ciphertext must be ${p.ct} bytes`);
      return u8(nodeCrypto.decapsulate(keys.privateOf(privateKey), ciphertext));
    },
  };
}

function supportsGenerate(name: string): boolean {
  try {
    generateKeyPairSync(name as "ml-dsa-44");
    return true;
  } catch {
    return false;
  }
}

/** A provider backed by node:crypto. PQ algorithms are offered only when this runtime supports them. */
export function node(): CryptoProvider {
  const hasDsa = supportsGenerate("ml-dsa-44");
  const hasKem = typeof nodeCrypto.encapsulate === "function" && typeof nodeCrypto.decapsulate === "function" && supportsGenerate("ml-kem-768");
  const hashes = new Map<HashAlg, Hash>();
  const signatures = new Map<SignatureAlg, SignatureScheme>();
  const kems = new Map<KemAlg, Kem>();
  return {
    name: "node",
    randomBytes(length) {
      return randomFillSync(new Uint8Array(length));
    },
    hash(alg) {
      const name = HASH_NAMES[alg];
      if (!name) return undefined;
      let h = hashes.get(alg);
      if (!h) hashes.set(alg, (h = nodeHash(name)));
      return h;
    },
    aead: (alg) => (alg === "A256GCM" ? a256gcm : undefined),
    signature(alg) {
      let s = signatures.get(alg);
      if (s) return s;
      if (alg === "ES256") s = makeEs256();
      else if (alg === "EdDSA") s = makeEdDsa();
      else if (alg === "RS256") s = makeRs256();
      else if (hasDsa && alg in DSA_PARAMS) s = makeMlDsa(alg);
      if (s) signatures.set(alg, s);
      return s;
    },
    kem(alg) {
      if (!hasKem || !(alg in KEM_PARAMS)) return undefined;
      let k = kems.get(alg);
      if (!k) kems.set(alg, (k = makeMlKem(alg)));
      return k;
    },
  };
}
