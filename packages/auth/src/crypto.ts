import { b64urlDecode, b64urlDecodeString, b64urlEncode, concat, fromUtf8, hex, timingSafeEqual, utf8 } from "./bytes.js";
import { createCryptoSuite } from "./crypto/suite.js";
import type { CryptoSuite } from "./crypto/types.js";

export type Secret = string | string[];

export function secretList(secret: Secret | undefined): string[] {
  if (!secret) return [];
  return (Array.isArray(secret) ? secret : [secret]).filter((s) => typeof s === "string" && s.length > 0);
}

let defaultSuite: CryptoSuite | undefined;

/** The suite used when a caller does not supply one: just the built-in provider. */
export function getDefaultSuite(): CryptoSuite {
  return (defaultSuite ??= createCryptoSuite());
}

export async function deriveKey(suite: CryptoSuite, secret: string, purpose: string): Promise<Uint8Array> {
  return suite.hash("SHA-256").hkdf(utf8(secret), utf8(purpose), utf8(`Krate Auth Generated Encryption Key (${purpose})`), 32);
}

const toBytes = (input: string | Uint8Array): Uint8Array => (typeof input === "string" ? utf8(input) : input);

export async function sha256Bytes(suite: CryptoSuite, input: string | Uint8Array): Promise<Uint8Array> {
  return suite.hash("SHA-256").digest(toBytes(input));
}

export async function sha256Hex(suite: CryptoSuite, input: string | Uint8Array): Promise<string> {
  return hex(await sha256Bytes(suite, input));
}

export async function hmacSha256(suite: CryptoSuite, key: string | Uint8Array, data: string | Uint8Array): Promise<Uint8Array> {
  return suite.hash("SHA-256").hmac(toBytes(key), toBytes(data));
}

export interface TokenClaims {
  iss?: string;
  sub?: string;
  aud?: string | string[];
  iat?: number;
  nbf?: number;
  exp?: number;
  jti?: string;
  [key: string]: unknown;
}

export interface EncodeParams {
  /** Defaults to the built-in provider. */
  crypto?: CryptoSuite;
  token: TokenClaims;
  secret: Secret;
  salt: string;
  maxAge?: number;
  now?: number;
}

export interface DecodeParams {
  /** Defaults to the built-in provider. */
  crypto?: CryptoSuite;
  token: string | undefined | null;
  secret: Secret;
  salt: string;
  now?: number;
}

const keyIds = new WeakMap<CryptoSuite, Map<string, Promise<string>>>();

/** A stable, non-secret identifier for a secret: 6 bytes of HKDF-SHA-256(secret, salt "kid"). */
export function keyId(suite: CryptoSuite, secret: string): Promise<string> {
  let perSuite = keyIds.get(suite);
  if (!perSuite) keyIds.set(suite, (perSuite = new Map()));
  let id = perSuite.get(secret);
  if (!id) {
    id = Promise.resolve(suite.hash("SHA-256").hkdf(utf8(secret), utf8("kid"), utf8("Krate Auth Key Id"), 32)).then((okm) => b64urlEncode(okm.subarray(0, 6)));
    perSuite.set(secret, id);
    // A failed derivation is retried by the next call.
    const attempt = id;
    attempt.catch(() => {
      if (perSuite!.get(secret) === attempt) perSuite!.delete(secret);
    });
  }
  return id;
}

const SEAL_VERSION = "k1";

export async function encodeToken(params: EncodeParams): Promise<string> {
  const suite = params.crypto ?? getDefaultSuite();
  const secrets = secretList(params.secret);
  if (secrets.length === 0) throw new Error("a secret is required to encode a token");
  const now = Math.floor((params.now ?? Date.now()) / 1000);
  const claims: TokenClaims = { ...params.token, iat: now };
  if (params.maxAge !== undefined) claims.exp = now + params.maxAge;
  claims.jti = claims.jti ?? b64urlEncode(suite.randomBytes(12));
  const key = await deriveKey(suite, secrets[0]!, params.salt);
  const header = b64urlEncode(JSON.stringify({ alg: "dir", enc: "A256GCM", typ: "JWT", kid: await keyId(suite, secrets[0]!) }));
  const iv = suite.randomBytes(12);
  const sealed = await suite.aead("A256GCM").seal(key, iv, utf8(JSON.stringify(claims)), utf8(header));
  const ciphertext = sealed.subarray(0, -16);
  const tag = sealed.subarray(-16);
  return [header, "", b64urlEncode(iv), b64urlEncode(ciphertext), b64urlEncode(tag)].join(".");
}

/** Whether `exp` and `nbf`, where present, allow the token now. */
export function inValidityPeriod(claims: TokenClaims, nowMs = Date.now()): boolean {
  const now = Math.floor(nowMs / 1000);
  if (typeof claims.exp === "number" && claims.exp <= now) return false;
  return !(typeof claims.nbf === "number" && claims.nbf > now);
}

export async function decodeToken(params: DecodeParams): Promise<TokenClaims | null> {
  const { token } = params;
  const suite = params.crypto ?? getDefaultSuite();
  if (!token || typeof token !== "string") return null;
  const parts = token.split(".");
  if (parts.length !== 5) return null;
  const [header, encryptedKey, ivPart, ctPart, tagPart] = parts as [string, string, string, string, string];
  if (encryptedKey !== "") return null;
  try {
    const parsed = JSON.parse(b64urlDecodeString(header)) as { alg?: string; enc?: string; kid?: unknown };
    if (parsed.alg !== "dir" || parsed.enc !== "A256GCM") return null;
    const iv = b64urlDecode(ivPart);
    const sealed = concat(b64urlDecode(ctPart), b64urlDecode(tagPart));
    let candidates = secretList(params.secret);
    // Tokens minted before key ids existed carry no kid: try every secret.
    if (typeof parsed.kid === "string") candidates = await withKeyId(suite, candidates, parsed.kid);
    for (const secret of candidates) {
      let plain: Uint8Array;
      try {
        plain = await suite.aead("A256GCM").open(await deriveKey(suite, secret, params.salt), iv, sealed, utf8(header));
      } catch {
        continue;
      }
      const claims = JSON.parse(fromUtf8(plain)) as TokenClaims;
      return inValidityPeriod(claims, params.now) ? claims : null;
    }
    return null;
  } catch {
    return null;
  }
}

async function withKeyId(suite: CryptoSuite, secrets: string[], kid: string): Promise<string[]> {
  const out: string[] = [];
  for (const secret of secrets) if ((await keyId(suite, secret)) === kid) out.push(secret);
  return out;
}

/** Seals a string as `k1.<kid>.<base64url(iv || ciphertext || tag)>`, binding the prefix as AAD. */
export async function sealString(suite: CryptoSuite, plain: string, secret: string, purpose: string): Promise<string> {
  const prefix = `${SEAL_VERSION}.${await keyId(suite, secret)}`;
  const iv = suite.randomBytes(12);
  const sealed = await suite.aead("A256GCM").seal(await deriveKey(suite, secret, purpose), iv, utf8(plain), utf8(prefix));
  return `${prefix}.${b64urlEncode(concat(iv, sealed))}`;
}

/** Opens a sealed string. A value without a dot is the legacy unversioned format. */
export async function unsealString(suite: CryptoSuite, value: string, secrets: Secret, purpose: string): Promise<string | null> {
  let body = value;
  let aad: Uint8Array | undefined;
  let candidates = secretList(secrets);
  if (value.includes(".")) {
    const parts = value.split(".");
    if (parts.length !== 3 || parts[0] !== SEAL_VERSION) return null;
    aad = utf8(`${parts[0]}.${parts[1]}`);
    body = parts[2]!;
    candidates = await withKeyId(suite, candidates, parts[1]!);
  }
  let bytes: Uint8Array;
  try {
    bytes = b64urlDecode(body);
  } catch {
    return null;
  }
  if (bytes.length < 12 + 16) return null;
  const iv = bytes.subarray(0, 12);
  const sealed = bytes.subarray(12);
  for (const secret of candidates) {
    try {
      return fromUtf8(await suite.aead("A256GCM").open(await deriveKey(suite, secret, purpose), iv, sealed, aad));
    } catch {
      continue;
    }
  }
  return null;
}

export async function createCsrfToken(suite: CryptoSuite, secret: string): Promise<{ token: string; cookieValue: string }> {
  const token = b64urlEncode(suite.randomBytes(32));
  const hash = await sha256Hex(suite, `${token}${secret}`);
  return { token, cookieValue: `${token}|${hash}` };
}

export async function verifyCsrfCookie(suite: CryptoSuite, cookieValue: string | undefined, secrets: Secret): Promise<{ token: string; valid: boolean } | null> {
  if (!cookieValue) return null;
  const [token, hash] = cookieValue.split("|");
  if (!token || !hash) return null;
  for (const secret of secretList(secrets)) {
    if (timingSafeEqual(hash, await sha256Hex(suite, `${token}${secret}`))) return { token, valid: true };
  }
  return { token, valid: false };
}
