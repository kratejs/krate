import type { CryptoProvider, ExternalSigner } from "../crypto/types.js";
import type { TokenClaims } from "../crypto.js";

export type { TokenClaims };

export type TokenAlg = "EdDSA" | "ES256" | "ML-DSA-44" | "ML-DSA-65" | "ML-DSA-87";

/** A JSON Web Key. Only the members this package reads are named. */
export interface JsonWebKeyLike {
  kty: string;
  kid?: string;
  alg?: string;
  use?: string;
  [member: string]: unknown;
}

export interface JwkSet {
  keys: JsonWebKeyLike[];
}

export interface TokenOptions {
  /**
   * Ordered key ring. The first entry signs; every entry verifies and is published.
   * Entries are private JWKs, public JWKs (verify-only, e.g. a retired key) or ExternalSigner
   * objects (KMS / HSM). Defaults to the JSON in the AUTH_SIGNING_KEYS environment variable,
   * which is a JWK Set ({"keys":[...]}) or a bare array of JWKs.
   */
  keys?: Array<JsonWebKeyLike | ExternalSigner> | string;
  /** Defaults to the origin of AUTH_URL / NEXTAUTH_URL when set. */
  issuer?: string;
  /** Default audience for issued tokens, and the one verifyToken expects. */
  audience?: string | string[];
  /** Lifetime of issued tokens in seconds. Default 300. */
  maxAge?: number;
  /** Allowed clock skew in seconds when verifying. Default 5. */
  clockTolerance?: number;
  jwks?: {
    /** Serve the JWK Set at `{basePath}/jwks`. Default true. */
    enabled?: boolean;
    /** Serve ML-DSA (AKP) keys only at `{basePath}/jwks/pq` and leave them out of `/jwks`. Default false. */
    separatePostQuantum?: boolean;
  };
}

export interface IssueTokenParams {
  /** Defaults to the signed-in user of the current request scope. */
  subject?: string;
  audience?: string | string[];
  /** Extra claims. They must not set a registered claim (iss, sub, aud, iat, nbf, exp, jti). */
  claims?: Record<string, unknown>;
  /** Lifetime in seconds. */
  maxAge?: number;
}

export interface VerifyTokenOptions {
  audience?: string | string[];
}

export interface JwksOptions {
  /** true: only ML-DSA keys; false: only classical keys; omitted: every key. */
  postQuantum?: boolean;
}

export interface TokenVerifierOptions {
  /** A JWK Set, a URL to fetch one from, or a function that returns one. */
  jwks: JwkSet | string | (() => Promise<JwkSet>);
  /** The allowlist. A token whose `alg` is not listed is rejected. */
  algorithms: Array<TokenAlg | "RS256">;
  issuer?: string;
  audience?: string | string[];
  /** Seconds, default 5. */
  clockTolerance?: number;
  /** Seconds a fetched set is kept, default 300. */
  cacheTtl?: number;
  /**
   * Seconds a fetched set may still be used after `cacheTtl` when refreshing fails, default 3600.
   * Past that, tokens verify as null until a fetch succeeds.
   */
  maxStale?: number;
  /** Providers tried before the built-in pure-JS one. */
  crypto?: CryptoProvider[];
  fetch?: typeof fetch;
}

export interface GenerateSigningKeyOptions {
  crypto?: CryptoProvider[];
  kid?: string;
}

export interface SigningKeyPair {
  privateJwk: JsonWebKeyLike;
  publicJwk: JsonWebKeyLike;
}
