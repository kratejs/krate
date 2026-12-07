import { gcm } from "@noble/ciphers/aes";
import { ed25519 } from "@noble/curves/ed25519";
import { p256 } from "@noble/curves/p256";
import { hkdf } from "@noble/hashes/hkdf";
import { hmac } from "@noble/hashes/hmac";
import { sha1 } from "@noble/hashes/sha1";
import { sha256 } from "@noble/hashes/sha256";
import { sha384, sha512 } from "@noble/hashes/sha512";
import type { Aead, CryptoProvider, Hash, HashAlg, KeyPair, SignatureAlg, SignatureScheme } from "./types.js";

const HASHES = { "SHA-1": sha1, "SHA-256": sha256, "SHA-384": sha384, "SHA-512": sha512 } as const;

function hashFor(alg: HashAlg): Hash {
  const h = HASHES[alg];
  return {
    digest: (data) => h(data),
    hmac: (key, data) => hmac(h, key, data),
    hkdf: (ikm, salt, info, length) => hkdf(h, ikm, salt, info, length),
  };
}

const a256gcm: Aead = {
  keyLength: 32,
  nonceLength: 12,
  seal: (key, nonce, plaintext, aad) => gcm(key, nonce, aad).encrypt(plaintext),
  open: (key, nonce, sealed, aad) => gcm(key, nonce, aad).decrypt(sealed),
};

function bytesToBigInt(bytes: Uint8Array): bigint {
  let out = 0n;
  for (const b of bytes) out = (out << 8n) | BigInt(b);
  return out;
}

function modPow(base: bigint, exponent: bigint, modulus: bigint): bigint {
  let result = 1n;
  let b = base % modulus;
  let e = exponent;
  while (e > 0n) {
    if (e & 1n) result = (result * b) % modulus;
    e >>= 1n;
    b = (b * b) % modulus;
  }
  return result;
}

function equalBytes(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a[i]! ^ b[i]!;
  return diff === 0;
}

interface Der {
  tag: number;
  start: number;
  end: number;
}

// Minimal strict DER reader: definite minimal lengths only, single-byte tags.
function readDer(buf: Uint8Array, offset: number, limit: number): Der {
  if (offset + 2 > limit) throw new Error("truncated DER");
  const tag = buf[offset]!;
  if ((tag & 0x1F) === 0x1F) throw new Error("unsupported DER tag");
  let len = buf[offset + 1]!;
  let start = offset + 2;
  if (len & 0x80) {
    const n = len & 0x7F;
    if (n === 0 || n > 3 || start + n > limit) throw new Error("bad DER length");
    len = 0;
    for (let i = 0; i < n; i++) len = (len << 8) | buf[start + i]!;
    if (len < 0x80 || buf[start] === 0) throw new Error("non-minimal DER length");
    start += n;
  }
  if (start + len > limit) throw new Error("DER value overruns its container");
  return { tag, start, end: start + len };
}

function expectDer(buf: Uint8Array, offset: number, limit: number, tag: number): Der {
  const node = readDer(buf, offset, limit);
  if (node.tag !== tag) throw new Error("unexpected DER tag");
  return node;
}

const RSA_ALGORITHM_ID = Uint8Array.from([0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01, 0x05, 0x00]);

function readPositiveInteger(buf: Uint8Array, node: Der): Uint8Array {
  if (node.tag !== 0x02 || node.end === node.start) throw new Error("expected a DER INTEGER");
  let value = buf.subarray(node.start, node.end);
  if (value[0]! & 0x80) throw new Error("negative INTEGER");
  if (value.length > 1 && value[0] === 0) {
    if (!(value[1]! & 0x80)) throw new Error("non-minimal INTEGER");
    value = value.subarray(1);
  }
  return value;
}

/** Reads the modulus and exponent out of an RSA SubjectPublicKeyInfo. Throws on anything unexpected. */
function parseRsaSpki(spki: Uint8Array): { n: Uint8Array; e: Uint8Array } {
  const outer = expectDer(spki, 0, spki.length, 0x30);
  if (outer.end !== spki.length) throw new Error("trailing bytes after SPKI");
  const algEnd = expectDer(spki, outer.start, outer.end, 0x30).end;
  if (!equalBytes(spki.subarray(outer.start, algEnd), RSA_ALGORITHM_ID)) throw new Error("not an rsaEncryption key");
  const bits = expectDer(spki, algEnd, outer.end, 0x03);
  if (bits.end !== outer.end || spki[bits.start] !== 0) throw new Error("bad BIT STRING");
  const seq = expectDer(spki, bits.start + 1, bits.end, 0x30);
  if (seq.end !== bits.end) throw new Error("trailing bytes in RSAPublicKey");
  const nNode = readDer(spki, seq.start, seq.end);
  const eNode = readDer(spki, nNode.end, seq.end);
  if (eNode.end !== seq.end) throw new Error("trailing bytes in RSAPublicKey");
  return { n: readPositiveInteger(spki, nNode), e: readPositiveInteger(spki, eNode) };
}

const SHA256_DIGEST_INFO = Uint8Array.from([0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20]);

function rsaPkcs1Sha256Verify(spki: Uint8Array, digest: Uint8Array, signature: Uint8Array): boolean {
  const { n, e } = parseRsaSpki(spki);
  const modulus = bytesToBigInt(n);
  const k = n.length;
  if (signature.length !== k) return false;
  const s = bytesToBigInt(signature);
  if (s >= modulus) return false;
  let rest = modPow(s, bytesToBigInt(e), modulus);
  const em = new Uint8Array(k);
  for (let i = k - 1; i >= 0; i--) {
    em[i] = Number(rest & 0xFFn);
    rest >>= 8n;
  }
  const tLength = SHA256_DIGEST_INFO.length + digest.length;
  if (k < tLength + 11) return false;
  const expected = new Uint8Array(k);
  expected[1] = 0x01;
  expected.fill(0xFF, 2, k - tLength - 1);
  expected.set(SHA256_DIGEST_INFO, k - tLength);
  expected.set(digest, k - digest.length);
  return equalBytes(em, expected);
}

const es256: SignatureScheme = {
  generateKey(seed?: Uint8Array): KeyPair {
    const privateKey = seed ?? p256.utils.randomPrivateKey();
    if (!p256.utils.isValidPrivateKey(privateKey)) throw new Error("ES256 seed is not a valid P-256 scalar");
    return { privateKey: Uint8Array.from(privateKey), publicKey: p256.getPublicKey(privateKey, false) };
  },
  sign: (privateKey, message) => p256.sign(sha256(message), privateKey).toCompactRawBytes(),
  verify(publicKey, message, signature) {
    if (signature.length !== 64) return false;
    try {
      return p256.verify(signature, sha256(message), publicKey, { lowS: false, format: "compact", prehash: false });
    } catch {
      return false;
    }
  },
};

const eddsa: SignatureScheme = {
  generateKey(seed?: Uint8Array): KeyPair {
    const privateKey = seed ?? ed25519.utils.randomPrivateKey();
    if (privateKey.length !== 32) throw new Error("EdDSA seed must be 32 bytes");
    return { privateKey: Uint8Array.from(privateKey), publicKey: ed25519.getPublicKey(privateKey) };
  },
  sign: (privateKey, message) => ed25519.sign(message, privateKey),
  verify(publicKey, message, signature) {
    try {
      return ed25519.verify(signature, message, publicKey);
    } catch {
      return false;
    }
  },
};

const rs256: SignatureScheme = {
  verify(publicKey, message, signature) {
    try {
      return rsaPkcs1Sha256Verify(publicKey, sha256(message), signature);
    } catch {
      return false;
    }
  },
};

const SIGNATURES: Partial<Record<SignatureAlg, SignatureScheme>> = { ES256: es256, EdDSA: eddsa, RS256: rs256 };

export function noble(): CryptoProvider {
  return {
    name: "noble",
    hash: (alg) => (alg in HASHES ? hashFor(alg) : undefined),
    aead: (alg) => (alg === "A256GCM" ? a256gcm : undefined),
    signature: (alg) => SIGNATURES[alg],
  };
}
