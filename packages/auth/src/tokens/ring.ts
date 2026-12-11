import { b64urlEncode } from "../bytes.js";
import type { CryptoSuite, ExternalSigner } from "../crypto/types.js";
import { AuthError } from "../errors.js";
import { ALG_INFO, decorate, isTokenAlg, publicJwkOf, readJwk, thumbprint, JwkError } from "./jwk.js";
import type { JsonWebKeyLike, TokenAlg } from "./types.js";
import type { VerifyKey } from "./verify.js";

export interface RingKey extends VerifyKey {
  kid: string;
  alg: TokenAlg;
  /** The published form: public members plus kid, alg and use. */
  publicJwk: JsonWebKeyLike;
  sign?: (message: Uint8Array) => Promise<Uint8Array>;
}

export interface KeyRing {
  keys: RingKey[];
  algorithms: Set<string>;
}

function invalid(index: number, message: string): AuthError {
  return new AuthError("InvalidSigningKey", `tokens.keys[${index}]: ${message}`, 500);
}

function checkSignature(alg: TokenAlg, kid: string, signature: unknown): Uint8Array {
  const expected = ALG_INFO[alg].signature;
  if (!(signature instanceof Uint8Array)) throw new AuthError("SigningFailed", `the signer for key "${kid}" did not return a Uint8Array`, 500);
  if (signature.length === expected) return signature;
  if (alg === "ES256" && signature[0] === 0x30) {
    throw new AuthError("SigningFailed", `the signer for key "${kid}" returned a DER-encoded ECDSA signature (${signature.length} bytes); it must return the raw 64-byte r||s form (JOSE)`, 500);
  }
  throw new AuthError("SigningFailed", `the signer for key "${kid}" returned ${signature.length} bytes; ${alg} signatures are ${expected} bytes`, 500);
}

function supported(suite: CryptoSuite, alg: TokenAlg): void {
  try {
    suite.signature(alg);
  } catch (err) {
    throw new JwkError(err instanceof Error ? err.message : `no provider supplies ${alg}`);
  }
}

async function fromSigner(signer: ExternalSigner, suite: CryptoSuite): Promise<RingKey> {
  const alg = signer.alg;
  if (!isTokenAlg(alg)) throw new JwkError(`unsupported signer algorithm ${JSON.stringify(String(alg).slice(0, 32))}`);
  if (!(signer.publicKey instanceof Uint8Array) || signer.publicKey.length !== ALG_INFO[alg].publicKey) {
    throw new JwkError(`the signer's publicKey must be ${ALG_INFO[alg].publicKey} bytes for ${alg}`);
  }
  if (alg === "ES256" && signer.publicKey[0] !== 0x04) throw new JwkError("the ES256 publicKey must be an uncompressed point (0x04 || x || y)");
  if (signer.kid !== undefined && (typeof signer.kid !== "string" || signer.kid === "")) throw new JwkError('"kid" must be a non-empty string');
  supported(suite, alg);
  const base = publicJwkOf(alg, signer.publicKey);
  const kid = signer.kid ?? (await thumbprint(suite, base));
  return {
    kid,
    alg,
    publicKey: signer.publicKey,
    publicJwk: decorate(base, kid, alg),
    sign: async (message) => checkSignature(alg, kid, await signer.sign(message)),
  };
}

async function fromJwk(raw: unknown, suite: CryptoSuite): Promise<RingKey> {
  const parsed = await readJwk(raw, suite, { withPrivate: true });
  const alg = parsed.alg as TokenAlg;
  supported(suite, alg);
  const kid = parsed.kid ?? (await thumbprint(suite, parsed.publicJwk));
  const key: RingKey = { kid, alg, publicKey: parsed.publicKey, publicJwk: decorate(parsed.publicJwk, kid, alg) };
  const priv = parsed.privateKey;
  if (priv) {
    const scheme = suite.signature(alg);
    key.sign = async (message) => checkSignature(alg, kid, await scheme.sign!(priv, message));
  }
  return key;
}

/** Reads `tokens.keys` (or AUTH_SIGNING_KEYS) into a list of entries; null when nothing is configured. */
export function readKeySource(source: unknown): unknown[] | null {
  if (source === undefined || source === null) return null;
  let value = source;
  if (typeof source === "string") {
    if (source.trim() === "") return null;
    try {
      value = JSON.parse(source);
    } catch {
      throw new AuthError("InvalidSigningKey", "the signing keys are not valid JSON; expected a JWK Set ({\"keys\":[...]}) or an array of JWKs", 500);
    }
  }
  const list = Array.isArray(value) ? value : value && typeof value === "object" && Array.isArray((value as { keys?: unknown }).keys) ? (value as { keys: unknown[] }).keys : undefined;
  if (!list) throw new AuthError("InvalidSigningKey", "the signing keys must be a JWK Set ({\"keys\":[...]}) or an array of JWKs", 500);
  return list.length === 0 ? null : list;
}

export async function loadKeyRing(entries: unknown[], suite: CryptoSuite): Promise<KeyRing> {
  const keys: RingKey[] = [];
  const seen = new Set<string>();
  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i];
    let key: RingKey;
    try {
      const isSigner = entry !== null && typeof entry === "object" && typeof (entry as { sign?: unknown }).sign === "function";
      key = isSigner ? await fromSigner(entry as ExternalSigner, suite) : await fromJwk(entry, suite);
    } catch (err) {
      if (err instanceof JwkError) throw invalid(i, err.message);
      throw err;
    }
    if (seen.has(key.kid)) throw invalid(i, `duplicate kid ${JSON.stringify(key.kid.slice(0, 64))}`);
    seen.add(key.kid);
    keys.push(key);
  }
  if (!keys[0]!.sign) throw invalid(0, "the first entry signs, so it needs a private key (or an ExternalSigner); put verify-only keys after it");
  return { keys, algorithms: new Set(keys.map((k) => k.alg)) };
}

export function randomJti(suite: CryptoSuite): string {
  return b64urlEncode(suite.randomBytes(16));
}
