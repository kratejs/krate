import { b64urlDecode, b64urlEncode, concat, timingSafeEqual, utf8 } from "../bytes.js";
import { rsaSpki } from "../der.js";
import { AuthError } from "../errors.js";
import type { CryptoSuite } from "../crypto/types.js";
import type { JsonWebKeyLike, TokenAlg } from "./types.js";

export type VerifyAlg = TokenAlg | "RS256";

export const TOKEN_ALGS: readonly TokenAlg[] = ["EdDSA", "ES256", "ML-DSA-44", "ML-DSA-65", "ML-DSA-87"];

/** Raw public key and signature lengths per algorithm (FIPS 204 for ML-DSA). */
export const ALG_INFO: Record<TokenAlg, { publicKey: number; signature: number }> = {
  EdDSA: { publicKey: 32, signature: 64 },
  ES256: { publicKey: 65, signature: 64 },
  "ML-DSA-44": { publicKey: 1312, signature: 2420 },
  "ML-DSA-65": { publicKey: 1952, signature: 3309 },
  "ML-DSA-87": { publicKey: 2592, signature: 4627 },
};

export function isTokenAlg(value: unknown): value is TokenAlg {
  return typeof value === "string" && (TOKEN_ALGS as readonly string[]).includes(value);
}

/** A key problem. The message never contains key material. */
export class JwkError extends Error {}

export interface ParsedKey {
  alg: VerifyAlg;
  /** The `kid` member when the JWK has one. */
  kid?: string;
  /** Raw public key in the encoding SignatureScheme documents (SPKI DER for RS256). */
  publicKey: Uint8Array;
  /** Public members only, without kid/alg/use decoration (AKP and RSA keep their own). */
  publicJwk: JsonWebKeyLike;
  /** The seed or scalar, only when private parts were requested and present. */
  privateKey?: Uint8Array;
}

const B64URL = /^[A-Za-z0-9_-]+$/;

/** Strict base64url member of an exact decoded length (or any length when `length` is omitted). */
function member(jwk: Record<string, unknown>, name: string, length?: number): Uint8Array {
  const value = jwk[name];
  if (typeof value !== "string" || !B64URL.test(value) || value.length % 4 === 1) throw new JwkError(`member "${name}" is missing or not base64url`);
  const bytes = b64urlDecode(value);
  if (length !== undefined && bytes.length !== length) throw new JwkError(`member "${name}" must decode to ${length} bytes, not ${bytes.length}`);
  return bytes;
}

function strip(bytes: Uint8Array): Uint8Array {
  let i = 0;
  while (i < bytes.length - 1 && bytes[i] === 0) i++;
  return bytes.subarray(i);
}

function bitLength(bytes: Uint8Array): number {
  const b = strip(bytes);
  if (b.length === 0 || b[0] === 0) return 0;
  return (b.length - 1) * 8 + (32 - Math.clz32(b[0]!));
}

/** The public members of a key in the JWK form this package publishes (without kid, alg and use for OKP/EC). */
export function publicJwkOf(alg: TokenAlg, publicKey: Uint8Array): JsonWebKeyLike {
  if (alg === "EdDSA") return { kty: "OKP", crv: "Ed25519", x: b64urlEncode(publicKey) };
  if (alg === "ES256") return { kty: "EC", crv: "P-256", x: b64urlEncode(publicKey.subarray(1, 33)), y: b64urlEncode(publicKey.subarray(33, 65)) };
  return { kty: "AKP", alg, pub: b64urlEncode(publicKey) };
}

/** The published form of a public key: its members plus kid, alg and use. */
export function decorate(base: JsonWebKeyLike, kid: string, alg: TokenAlg): JsonWebKeyLike {
  return { ...base, kid, alg, use: "sig" };
}

function describe(value: string): string {
  return JSON.stringify(value.length > 32 ? value.slice(0, 32) + "..." : value);
}

/**
 * Parses and validates one JWK. With `withPrivate` a private part is decoded and checked
 * against the public part by deriving the public key from it (RFC 9964 warns that a
 * mismatched pair can leak the key). Throws JwkError.
 */
export async function readJwk(
  raw: unknown,
  suite: CryptoSuite,
  options: { withPrivate?: boolean; allowRsa?: boolean } = {},
): Promise<ParsedKey> {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) throw new JwkError("the key is not a JSON object");
  const jwk = raw as Record<string, unknown>;
  if (jwk.use !== undefined && jwk.use !== "sig") throw new JwkError('"use" must be "sig" when present');
  if (jwk.kid !== undefined && (typeof jwk.kid !== "string" || jwk.kid === "")) throw new JwkError('"kid" must be a non-empty string');
  if (jwk.alg !== undefined && typeof jwk.alg !== "string") throw new JwkError('"alg" must be a string');

  let alg: VerifyAlg;
  let publicKey: Uint8Array;
  let publicJwk: JsonWebKeyLike;
  let privateName: string | undefined;
  switch (jwk.kty) {
    case "OKP": {
      if (jwk.crv !== "Ed25519") throw new JwkError('OKP keys must use crv "Ed25519"');
      alg = "EdDSA";
      publicKey = member(jwk, "x", 32);
      publicJwk = { kty: "OKP", crv: "Ed25519", x: jwk.x as string };
      privateName = "d";
      break;
    }
    case "EC": {
      if (jwk.crv !== "P-256") throw new JwkError('EC keys must use crv "P-256"');
      alg = "ES256";
      publicKey = concat(Uint8Array.of(0x04), member(jwk, "x", 32), member(jwk, "y", 32));
      publicJwk = { kty: "EC", crv: "P-256", x: jwk.x as string, y: jwk.y as string };
      privateName = "d";
      break;
    }
    case "AKP": {
      if (typeof jwk.alg !== "string") throw new JwkError('AKP keys need an "alg" member');
      if (!isTokenAlg(jwk.alg) || !jwk.alg.startsWith("ML-DSA")) throw new JwkError(`unsupported AKP algorithm ${describe(jwk.alg)}`);
      alg = jwk.alg;
      publicKey = member(jwk, "pub", ALG_INFO[alg].publicKey);
      publicJwk = { kty: "AKP", alg, pub: jwk.pub as string };
      privateName = "priv";
      break;
    }
    case "RSA": {
      if (!options.allowRsa) throw new JwkError("RSA keys are verify-only: use createTokenVerifier with algorithms: [\"RS256\"]");
      alg = "RS256";
      const n = member(jwk, "n");
      const e = strip(member(jwk, "e"));
      if (bitLength(n) < 2048) throw new JwkError("RSA keys must be at least 2048 bits");
      if (e.length > 4 || (e[e.length - 1]! & 1) === 0 || (e.length === 1 && e[0]! < 3)) throw new JwkError('invalid RSA exponent "e"');
      publicKey = rsaSpki(n, e);
      publicJwk = { kty: "RSA", n: jwk.n as string, e: jwk.e as string };
      break;
    }
    default:
      throw new JwkError(`unsupported key type ${typeof jwk.kty === "string" ? describe(jwk.kty) : "(missing kty)"}`);
  }
  if (jwk.alg !== undefined && jwk.alg !== alg) throw new JwkError(`"alg" ${describe(jwk.alg as string)} does not match the key, which is ${alg}`);

  const out: ParsedKey = { alg, publicKey, publicJwk };
  if (typeof jwk.kid === "string") out.kid = jwk.kid;

  if (options.withPrivate && privateName !== undefined && jwk[privateName] !== undefined) {
    const priv = member(jwk, privateName, 32);
    let scheme;
    try {
      scheme = suite.signature(alg);
    } catch (err) {
      throw new JwkError(err instanceof Error ? err.message : `no provider supplies ${alg}`);
    }
    if (!scheme.generateKey) throw new JwkError(`${alg} cannot sign in this runtime`);
    let derived: Uint8Array;
    try {
      derived = (await scheme.generateKey(priv)).publicKey;
    } catch {
      throw new JwkError("the private key is not valid");
    }
    if (!timingSafeEqual(derived, publicKey)) throw new JwkError("the private and public parts do not match");
    out.privateKey = priv;
  }
  return out;
}

const THUMBPRINT_MEMBERS: Record<string, string[]> = {
  OKP: ["crv", "kty", "x"],
  EC: ["crv", "kty", "x", "y"],
  AKP: ["alg", "kty", "pub"],
  RSA: ["e", "kty", "n"],
};

/** The RFC 7638 canonical JSON of a JWK's required members. */
export function thumbprintInput(jwk: Record<string, unknown>): string {
  const names = typeof jwk.kty === "string" && Object.hasOwn(THUMBPRINT_MEMBERS, jwk.kty) ? THUMBPRINT_MEMBERS[jwk.kty] : undefined;
  if (!names) throw new AuthError("InvalidJwk", "jwkThumbprint supports the key types OKP, EC, AKP and RSA", 400);
  const out: Record<string, string> = {};
  for (const name of names) {
    const value = jwk[name];
    if (typeof value !== "string" || value === "") throw new AuthError("InvalidJwk", `the ${jwk.kty} key has no "${name}" member`, 400);
    out[name] = value;
  }
  return JSON.stringify(out);
}

export async function thumbprint(suite: CryptoSuite, jwk: Record<string, unknown>): Promise<string> {
  return b64urlEncode(await suite.hash("SHA-256").digest(utf8(thumbprintInput(jwk))));
}
