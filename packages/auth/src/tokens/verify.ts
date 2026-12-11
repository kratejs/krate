import { b64urlDecode, fromUtf8, utf8 } from "../bytes.js";
import type { CryptoSuite } from "../crypto/types.js";
import { ALG_INFO, isTokenAlg, type VerifyAlg } from "./jwk.js";
import type { TokenClaims } from "./types.js";

export const MAX_TOKEN_LENGTH = 16 * 1024;
const MAX_RSA_SIGNATURE = 1024;
const B64URL = /^[A-Za-z0-9_-]+$/;

export interface VerifyKey {
  kid?: string;
  alg: VerifyAlg;
  /** Raw public key in the encoding SignatureScheme documents (SPKI DER for RS256). */
  publicKey: Uint8Array;
}

export interface ParsedJws {
  alg: VerifyAlg;
  kid?: string;
  signingInput: Uint8Array;
  signature: Uint8Array;
  payload: string;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function parseJson(text: string): Record<string, unknown> | null {
  try {
    const value: unknown = JSON.parse(text);
    return isObject(value) ? value : null;
  } catch {
    return null;
  }
}

/**
 * Structural checks that run before any key lookup or crypto: size, three base64url
 * parts, a header whose `alg` is on the allowlist and has no `crit`, and a signature
 * of the exact length for that algorithm.
 */
export function parseJws(token: unknown, allowed: ReadonlySet<string>): ParsedJws | null {
  if (typeof token !== "string" || token.length > MAX_TOKEN_LENGTH) return null;
  const parts = token.split(".");
  if (parts.length !== 3) return null;
  for (const part of parts) if (!B64URL.test(part) || part.length % 4 === 1) return null;
  const [encodedHeader, encodedPayload, encodedSignature] = parts as [string, string, string];
  let header: Record<string, unknown> | null;
  let payload: string;
  let signature: Uint8Array;
  try {
    header = parseJson(fromUtf8(b64urlDecode(encodedHeader)));
    payload = fromUtf8(b64urlDecode(encodedPayload));
    signature = b64urlDecode(encodedSignature);
  } catch {
    return null;
  }
  if (!header || "crit" in header) return null;
  const alg = header.alg;
  if (typeof alg !== "string" || !allowed.has(alg)) return null;
  if (header.kid !== undefined && typeof header.kid !== "string") return null;
  const expected = isTokenAlg(alg) ? ALG_INFO[alg].signature : undefined;
  if (expected !== undefined ? signature.length !== expected : alg !== "RS256" || signature.length === 0 || signature.length > MAX_RSA_SIGNATURE) return null;
  const parsed: ParsedJws = { alg: alg as VerifyAlg, signingInput: utf8(`${encodedHeader}.${encodedPayload}`), signature, payload };
  if (typeof header.kid === "string") parsed.kid = header.kid;
  return parsed;
}

/**
 * The header never selects a key type by itself. With a `kid` only the key with that
 * id is considered, and its algorithm must equal the header's; without one only keys
 * of the header's algorithm are tried.
 */
export function selectKeys<K extends VerifyKey>(keys: readonly K[], jws: Pick<ParsedJws, "alg" | "kid">): K[] {
  return keys.filter((k) => k.alg === jws.alg && (jws.kid === undefined || k.kid === jws.kid));
}

export async function verifySignature(suite: CryptoSuite, jws: ParsedJws, candidates: readonly VerifyKey[]): Promise<boolean> {
  for (const key of candidates) {
    try {
      if (await suite.signature(key.alg).verify(key.publicKey, jws.signingInput, jws.signature)) return true;
    } catch {
      // a key the suite cannot use is not a match
    }
  }
  return false;
}

export interface ClaimRules {
  issuer?: string;
  audience?: string | string[];
  /** Seconds. */
  clockTolerance: number;
  /** Unix seconds; defaults to the current time. */
  now?: number;
}

function wanted(audience: string | string[] | undefined): string[] {
  if (audience === undefined) return [];
  return Array.isArray(audience) ? audience : [audience];
}

/** Parses the payload and applies the time, issuer and audience rules. null when any fails. */
export function checkClaims(payload: string, rules: ClaimRules): TokenClaims | null {
  const claims = parseJson(payload);
  if (!claims) return null;
  const now = rules.now ?? Math.floor(Date.now() / 1000);
  const tolerance = Number.isFinite(rules.clockTolerance) && rules.clockTolerance > 0 ? rules.clockTolerance : 0;
  const { exp, nbf, iat } = claims;
  if (typeof exp !== "number" || !Number.isFinite(exp) || now >= exp + tolerance) return null;
  if (nbf !== undefined && (typeof nbf !== "number" || !Number.isFinite(nbf) || nbf - tolerance > now)) return null;
  if (iat !== undefined && (typeof iat !== "number" || !Number.isFinite(iat) || iat - tolerance > now)) return null;
  if (rules.issuer !== undefined && claims.iss !== rules.issuer) return null;
  const expected = wanted(rules.audience);
  if (expected.length > 0) {
    const aud = claims.aud;
    const have = typeof aud === "string" ? [aud] : Array.isArray(aud) && aud.every((a) => typeof a === "string") ? (aud as string[]) : [];
    if (!expected.some((a) => have.includes(a))) return null;
  }
  return claims as TokenClaims;
}
