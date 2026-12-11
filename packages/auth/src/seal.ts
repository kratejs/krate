import { createCryptoSuite } from "./crypto/suite.js";
import type { CryptoProvider, KemAlg } from "./crypto/types.js";
import { generateKemKeyWith, openSealedStringWith, openSealedWith, sealToWith, type KemPrivateKey, type KemPublicKey } from "./seal-core.js";

export type { KemPrivateKey, KemPublicKey };

export interface SealOptions {
  /** Cryptography providers, as in `crypto.providers`. The built-in provider is always last. */
  crypto?: CryptoProvider[];
  /** Bound into the key derivation: a value opens only with the same context it was sealed with. */
  context?: string;
}

/**
 * A new key pair for sealing. X-Wing (hybrid ML-KEM-768 and X25519) is the recommended
 * algorithm; it and the ML-KEM sizes need a provider from "@krate/auth/pqc" or a native one.
 * Keep `privateKey` secret and hand `publicKey` to whoever seals.
 */
export function generateKemKey(alg: KemAlg, options: { crypto?: CryptoProvider[] } = {}): Promise<KemPublicKey & KemPrivateKey> {
  return generateKemKeyWith(createCryptoSuite(options.crypto ?? []), alg);
}

/**
 * Seals data to a public key so only the holder of the private key can read it.
 * The result is a Krate-specific `kx1.` string, not JWE.
 */
export function sealTo(recipient: KemPublicKey, plaintext: string | Uint8Array, options: SealOptions = {}): Promise<string> {
  return sealToWith(createCryptoSuite(options.crypto ?? []), recipient, plaintext, options.context);
}

/**
 * Opens a value from `sealTo`. Resolves null for anything invalid, including a wrong key or context.
 * Throws for a missing algorithm provider or a malformed key.
 */
export function openSealed(key: KemPrivateKey, sealed: string, options: SealOptions = {}): Promise<Uint8Array | null> {
  return openSealedWith(createCryptoSuite(options.crypto ?? []), key, sealed, options.context);
}

/** Like `openSealed`, for a value sealed from a string. */
export function openSealedString(key: KemPrivateKey, sealed: string, options: SealOptions = {}): Promise<string | null> {
  return openSealedStringWith(createCryptoSuite(options.crypto ?? []), key, sealed, options.context);
}
