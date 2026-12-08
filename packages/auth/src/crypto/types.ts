export type Awaitable<T> = T | Promise<T>;

export type HashAlg = "SHA-1" | "SHA-256" | "SHA-384" | "SHA-512";
export type AeadAlg = "A256GCM";
export type ClassicalSignatureAlg = "ES256" | "EdDSA" | "RS256";
export type PostQuantumSignatureAlg = "ML-DSA-44" | "ML-DSA-65" | "ML-DSA-87";
export type SignatureAlg = ClassicalSignatureAlg | PostQuantumSignatureAlg;
export type KemAlg = "ML-KEM-768" | "ML-KEM-1024" | "X-Wing";

export const HASH_ALGS: readonly HashAlg[] = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"];
export const AEAD_ALGS: readonly AeadAlg[] = ["A256GCM"];
export const SIGNATURE_ALGS: readonly SignatureAlg[] = ["ES256", "EdDSA", "RS256", "ML-DSA-44", "ML-DSA-65", "ML-DSA-87"];
export const KEM_ALGS: readonly KemAlg[] = ["ML-KEM-768", "ML-KEM-1024", "X-Wing"];

/** AES-256-GCM style sealing. `seal` returns ciphertext followed by the 16-byte tag. */
export interface Aead {
  readonly keyLength: number;
  readonly nonceLength: number;
  seal(key: Uint8Array, nonce: Uint8Array, plaintext: Uint8Array, aad?: Uint8Array): Awaitable<Uint8Array>;
  /** Throws when the tag does not verify. */
  open(key: Uint8Array, nonce: Uint8Array, sealed: Uint8Array, aad?: Uint8Array): Awaitable<Uint8Array>;
}

export interface KeyPair {
  publicKey: Uint8Array;
  /** The private key in its seed form (see SignatureScheme and Kem for the per-algorithm encoding). */
  privateKey: Uint8Array;
}

/**
 * Keys cross this interface as raw bytes:
 * - ES256: public key is the 65-byte uncompressed SEC1 point, private key the 32-byte scalar,
 *   signatures are the 64-byte r||s form (JOSE), never DER.
 * - EdDSA: Ed25519, 32-byte public key, 32-byte seed, 64-byte signature.
 * - RS256: verify only. The public key is SubjectPublicKeyInfo DER. RSASSA-PKCS1-v1_5 with SHA-256.
 * - ML-DSA-44/65/87: FIPS 204 public key encoding, private key is the 32-byte seed,
 *   signatures are hedged with an empty context (RFC 9964).
 * `message` is the unhashed message; the scheme applies its own hash.
 */
export interface SignatureScheme {
  /** Absent for verify-only schemes. With a seed the result is deterministic. */
  generateKey?(seed?: Uint8Array): Awaitable<KeyPair>;
  /** Absent for verify-only schemes. */
  sign?(privateKey: Uint8Array, message: Uint8Array): Awaitable<Uint8Array>;
  /** Resolves false for a bad signature or malformed input; never throws for those. */
  verify(publicKey: Uint8Array, message: Uint8Array, signature: Uint8Array): Awaitable<boolean>;
}

/**
 * - ML-KEM-768/1024: FIPS 203 encapsulation key, private key is the 64-byte seed (d || z).
 * - X-Wing: ML-KEM-768 + X25519, 1216-byte public key, 32-byte seed, 1120-byte ciphertext.
 * The shared secret is always 32 bytes.
 */
export interface Kem {
  readonly publicKeyLength: number;
  readonly ciphertextLength: number;
  readonly seedLength: number;
  generateKey(seed?: Uint8Array): Awaitable<KeyPair>;
  encapsulate(publicKey: Uint8Array): Awaitable<{ sharedSecret: Uint8Array; ciphertext: Uint8Array }>;
  /** A wrong key or tampered ciphertext yields a different secret (implicit rejection), not an error. */
  decapsulate(privateKey: Uint8Array, ciphertext: Uint8Array): Awaitable<Uint8Array>;
}

/**
 * A source of cryptographic primitives. Every member is optional: a provider
 * implements what it can, and the first provider in `crypto.providers` that
 * supplies an algorithm wins. The built-in pure-JS provider is always last.
 */
export interface CryptoProvider {
  readonly name: string;
  randomBytes?(length: number): Uint8Array;
  /** Return undefined for an algorithm this provider does not implement. */
  hash?(alg: HashAlg): Hash | undefined;
  aead?(alg: AeadAlg): Aead | undefined;
  signature?(alg: SignatureAlg): SignatureScheme | undefined;
  kem?(alg: KemAlg): Kem | undefined;
}

export interface Hash {
  digest(data: Uint8Array): Awaitable<Uint8Array>;
  hmac(key: Uint8Array, data: Uint8Array): Awaitable<Uint8Array>;
  hkdf(ikm: Uint8Array, salt: Uint8Array, info: Uint8Array, length: number): Awaitable<Uint8Array>;
}

/** The resolved algorithm table of an auth instance. Lookups throw an AuthError for a missing algorithm. */
export interface CryptoSuite {
  readonly providers: readonly CryptoProvider[];
  randomBytes(length: number): Uint8Array;
  hash(alg: HashAlg): Hash;
  aead(alg: AeadAlg): Aead;
  signature(alg: SignatureAlg): SignatureScheme;
  kem(alg: KemAlg): Kem;
  /** True when some provider supplies the algorithm. */
  supports(kind: "hash" | "aead" | "signature" | "kem", alg: string): boolean;
  /** The name of the provider serving an algorithm, for debug logging. */
  providerFor(kind: "hash" | "aead" | "signature" | "kem", alg: string): string | undefined;
}

/** A signing key that never enters the process, for KMS and HSM backends. */
export interface ExternalSigner {
  alg: Exclude<SignatureAlg, "RS256">;
  /** Defaults to the RFC 7638 thumbprint of the public key. */
  kid?: string;
  /** Raw public key in the encoding SignatureScheme documents for `alg`. */
  publicKey: Uint8Array;
  /** Returns the signature in the encoding SignatureScheme documents for `alg`. */
  sign(message: Uint8Array): Promise<Uint8Array>;
}

export interface CryptoOptions {
  /** Tried in order, before the built-in pure-JS provider. */
  providers?: CryptoProvider[];
}
