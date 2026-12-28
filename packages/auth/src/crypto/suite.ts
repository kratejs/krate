import { AuthError } from "../errors.js";
import type {
  Aead,
  AeadAlg,
  CryptoProvider,
  CryptoSuite,
  Hash,
  HashAlg,
  Kem,
  KemAlg,
  KeyPair,
  SignatureAlg,
  SignatureScheme,
} from "./types.js";

type Kind = "hash" | "aead" | "signature" | "kem";

const POST_QUANTUM = /^(ML-DSA|ML-KEM|X-Wing)/;

function unsupported(kind: Kind, alg: string): AuthError {
  const hint = POST_QUANTUM.test(alg)
    ? 'import { node } from "@krate/auth/crypto/node" or { webcrypto } from "@krate/auth/crypto/webcrypto" (when the runtime supports it), or a provider from "@krate/auth/pqc"'
    : 'import { node } from "@krate/auth/crypto/node" or { webcrypto } from "@krate/auth/crypto/webcrypto"';
  return new AuthError("UnsupportedAlgorithm", `No crypto provider supplies the ${kind} algorithm "${alg}". Add one to \`crypto.providers\`: ${hint}.`, 500);
}

let nobleProvider: Promise<CryptoProvider> | undefined;

/** Test seam: replaces the dynamic import of the noble module. */
export const nobleLoader: { load: () => Promise<{ noble: () => CryptoProvider }> } = { load: () => import("./noble.js") };

function loadNoble(): Promise<CryptoProvider> {
  if (nobleProvider) return nobleProvider;
  const attempt = nobleLoader.load().then((m) => m.noble());
  nobleProvider = attempt;
  // A failed load is retried by the next call.
  attempt.catch(() => {
    if (nobleProvider === attempt) nobleProvider = undefined;
  });
  return attempt;
}

function lazyHash(alg: HashAlg): Hash {
  const real = async () => (await loadNoble()).hash!(alg)!;
  return {
    digest: async (data) => (await real()).digest(data),
    hmac: async (key, data) => (await real()).hmac(key, data),
    hkdf: async (ikm, salt, info, length) => (await real()).hkdf(ikm, salt, info, length),
  };
}

function lazyAead(alg: AeadAlg): Aead {
  const real = async () => (await loadNoble()).aead!(alg)!;
  return {
    keyLength: 32,
    nonceLength: 12,
    seal: async (key, nonce, plaintext, aad) => (await real()).seal(key, nonce, plaintext, aad),
    open: async (key, nonce, sealed, aad) => (await real()).open(key, nonce, sealed, aad),
  };
}

function lazySignature(alg: SignatureAlg): SignatureScheme {
  const real = async () => (await loadNoble()).signature!(alg)!;
  const scheme: SignatureScheme = {
    verify: async (publicKey, message, signature) => (await real()).verify(publicKey, message, signature),
  };
  if (alg !== "RS256") {
    scheme.generateKey = async (seed?: Uint8Array): Promise<KeyPair> => (await real()).generateKey!(seed) as Promise<KeyPair>;
    scheme.sign = async (privateKey, message) => (await real()).sign!(privateKey, message);
  }
  return scheme;
}

const CLASSICAL_HASHES: readonly string[] = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"];
const CLASSICAL_SIGNATURES: readonly string[] = ["ES256", "EdDSA", "RS256"];

/** The pure-JS fallback. It declares its algorithms statically and loads the noble code on first use. */
function builtin(): CryptoProvider {
  return {
    name: "noble",
    hash: (alg) => (CLASSICAL_HASHES.includes(alg) ? lazyHash(alg) : undefined),
    aead: (alg) => (alg === "A256GCM" ? lazyAead(alg) : undefined),
    signature: (alg) => (CLASSICAL_SIGNATURES.includes(alg) ? lazySignature(alg) : undefined),
  };
}

function fillRandom(length: number): Uint8Array {
  const out = new Uint8Array(length);
  globalThis.crypto.getRandomValues(out);
  return out;
}

export function createCryptoSuite(providers: CryptoProvider[] = []): CryptoSuite {
  const all: CryptoProvider[] = [...providers, builtin()];
  const cache = new Map<string, { impl: unknown; provider: string } | null>();

  function resolve(kind: Kind, alg: string): { impl: unknown; provider: string } | null {
    const key = `${kind}:${alg}`;
    const hit = cache.get(key);
    if (hit !== undefined) return hit;
    let found: { impl: unknown; provider: string } | null = null;
    for (const p of all) {
      const lookup = p[kind] as ((a: string) => unknown) | undefined;
      const impl = lookup?.call(p, alg);
      if (impl !== undefined) {
        found = { impl, provider: p.name };
        break;
      }
    }
    cache.set(key, found);
    return found;
  }

  function need<T>(kind: Kind, alg: string): T {
    const found = resolve(kind, alg);
    if (!found) throw unsupported(kind, alg);
    return found.impl as T;
  }

  const source = all.find((p) => p.randomBytes);

  return {
    providers: all,
    randomBytes: source ? (length) => source.randomBytes!(length) : fillRandom,
    hash: (alg) => need<Hash>("hash", alg),
    aead: (alg) => need<Aead>("aead", alg),
    signature: (alg) => need<SignatureScheme>("signature", alg),
    kem: (alg: KemAlg) => need<Kem>("kem", alg),
    supports: (kind, alg) => resolve(kind, alg) !== null,
    providerFor: (kind, alg) => resolve(kind, alg)?.provider,
  };
}

const STANDARD_PROVIDERS = ["noble", "node", "webcrypto"];

/** False when an app's own provider serves SHA-256 or A256GCM: it may hold keys or policy nothing else has. */
export function standardCrypto(suite: CryptoSuite): boolean {
  return [suite.providerFor("hash", "SHA-256"), suite.providerFor("aead", "A256GCM")].every((name) => name !== undefined && STANDARD_PROVIDERS.includes(name));
}
