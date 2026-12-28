import { b64urlDecode, b64urlEncode, concat, fromUtf8, utf8 } from "./bytes.js";
import { KEM_ALGS, type CryptoSuite, type Kem, type KemAlg } from "./crypto/types.js";
import { standardCrypto } from "./crypto/suite.js";
import { AuthError } from "./errors.js";
import { krateHost } from "./host.js";

export interface KemPublicKey {
  alg: KemAlg;
  /** base64url */
  publicKey: string;
}

export interface KemPrivateKey {
  alg: KemAlg;
  /** base64url seed */
  privateKey: string;
}

const VERSION = "kx1";
const INFO = "Krate Auth sealTo v1";
const MAX_SEALED_LENGTH = 1024 * 1024;
const ZERO_SALT = new Uint8Array(32);

function misuse(message: string): AuthError {
  return new AuthError("Configuration", message, 500);
}

function kemFor(suite: CryptoSuite, alg: unknown): Kem {
  if (typeof alg !== "string" || !KEM_ALGS.includes(alg as KemAlg)) {
    throw misuse(`unknown sealing algorithm ${JSON.stringify(String(alg).slice(0, 32))}; use ${KEM_ALGS.join(", ")}`);
  }
  return suite.kem(alg as KemAlg);
}

function keyBytes(value: unknown, length: number, what: string): Uint8Array {
  let bytes: Uint8Array | undefined;
  if (typeof value === "string") {
    try {
      bytes = b64urlDecode(value);
    } catch {
      bytes = undefined;
    }
  }
  if (!bytes || bytes.length !== length) throw misuse(`${what} must be ${length} bytes, base64url encoded`);
  return bytes;
}

/** Checks a key's algorithm and encoding. Throws for a key that can never work. */
export function checkKemKey(suite: CryptoSuite, key: Partial<KemPublicKey & KemPrivateKey>, part: "publicKey" | "privateKey"): Uint8Array {
  const kem = kemFor(suite, key?.alg);
  return part === "publicKey" ? keyBytes(key.publicKey, kem.publicKeyLength, `the ${key.alg} public key`) : keyBytes(key.privateKey, kem.seedLength, `the ${key.alg} private key`);
}

export async function generateKemKeyWith(suite: CryptoSuite, alg: KemAlg): Promise<KemPublicKey & KemPrivateKey> {
  const pair = await kemFor(suite, alg).generateKey();
  return { alg, publicKey: b64urlEncode(pair.publicKey), privateKey: b64urlEncode(pair.privateKey) };
}

async function deriveAead(suite: CryptoSuite, sharedSecret: Uint8Array, alg: string, context: string): Promise<{ key: Uint8Array; nonce: Uint8Array }> {
  const info = concat(utf8(INFO), new Uint8Array(1), utf8(alg), new Uint8Array(1), utf8(context));
  const okm = await suite.hash("SHA-256").hkdf(sharedSecret, ZERO_SALT, info, 44);
  return { key: okm.subarray(0, 32), nonce: okm.subarray(32, 44) };
}

// The pure-JS providers. Sealing goes to the Krate server in one step only
// when they would do it: a provider the app put first keeps the work.
const PQC_PROVIDERS = ["pqc", "ml-kem", "x-wing"];

function sealingHost(suite: CryptoSuite, alg: KemAlg) {
  const run = krateHost()?.crypto;
  return run && PQC_PROVIDERS.includes(suite.providerFor("kem", alg) ?? "") && standardCrypto(suite) ? run : undefined;
}

/** `kx1.<alg>.<kem ciphertext>.<aead ciphertext and tag>`, all base64url. */
export async function sealToWith(suite: CryptoSuite, recipient: KemPublicKey, plaintext: string | Uint8Array, context = ""): Promise<string> {
  const publicKey = checkKemKey(suite, recipient, "publicKey");
  const kem = suite.kem(recipient.alg);
  const bytes = typeof plaintext === "string" ? utf8(plaintext) : plaintext;
  const host = sealingHost(suite, recipient.alg);
  if (host) {
    const reply = await host({ op: "seal", alg: recipient.alg, publicKey: recipient.publicKey, plaintext: b64urlEncode(bytes), context }).catch(() => null);
    if (typeof reply?.sealed === "string" && reply.sealed.startsWith(`${VERSION}.${recipient.alg}.`)) return reply.sealed;
  }
  const { sharedSecret, ciphertext } = await kem.encapsulate(publicKey);
  // Every encapsulation yields a fresh shared secret, so the derived key is single use and a derived nonce cannot repeat under it.
  const { key, nonce } = await deriveAead(suite, sharedSecret, recipient.alg, context);
  const prefix = `${VERSION}.${recipient.alg}.${b64urlEncode(ciphertext)}`;
  const sealed = await suite.aead("A256GCM").seal(key, nonce, bytes, utf8(prefix));
  return `${prefix}.${b64urlEncode(sealed)}`;
}

/** Null for anything invalid; throws only for a missing algorithm or a malformed key. */
export async function openSealedWith(suite: CryptoSuite, key: KemPrivateKey, sealed: string, context = ""): Promise<Uint8Array | null> {
  const seed = checkKemKey(suite, key, "privateKey");
  const kem = suite.kem(key.alg);
  if (typeof sealed !== "string" || sealed.length > MAX_SEALED_LENGTH) return null;
  const parts = sealed.split(".");
  if (parts.length !== 4 || parts[0] !== VERSION || parts[1] !== key.alg) return null;
  try {
    const ciphertext = b64urlDecode(parts[2]!);
    if (ciphertext.length !== kem.ciphertextLength) return null;
    const body = b64urlDecode(parts[3]!);
    if (body.length < 16) return null;
    const host = sealingHost(suite, key.alg);
    if (host) {
      const reply = await host({ op: "open", alg: key.alg, privateKey: key.privateKey, sealed, context }).catch(() => null);
      if (typeof reply?.plaintext === "string") return b64urlDecode(reply.plaintext);
      if (reply?.plaintext === null) return null;
    }
    const sharedSecret = await kem.decapsulate(seed, ciphertext);
    const derived = await deriveAead(suite, sharedSecret, key.alg, context);
    return await suite.aead("A256GCM").open(derived.key, derived.nonce, body, utf8(`${parts[0]}.${parts[1]}.${parts[2]}`));
  } catch {
    return null;
  }
}

export async function openSealedStringWith(suite: CryptoSuite, key: KemPrivateKey, sealed: string, context = ""): Promise<string | null> {
  const plain = await openSealedWith(suite, key, sealed, context);
  if (!plain) return null;
  try {
    return fromUtf8(plain);
  } catch {
    return null;
  }
}
