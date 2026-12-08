import { b64urlEncode, utf8 } from "../bytes.js";
import type { CryptoSuite } from "../crypto/types.js";
import { AuthError } from "../errors.js";
import { numberOption } from "./numbers.js";
import { loadKeyRing, randomJti, readKeySource, type KeyRing } from "./ring.js";
import type { IssueTokenParams, JwkSet, JwksOptions, TokenClaims, TokenOptions, VerifyTokenOptions } from "./types.js";
import { checkClaims, parseJws, selectKeys, verifySignature } from "./verify.js";

const RESERVED = ["iss", "sub", "aud", "iat", "nbf", "exp", "jti"];

export interface TokenService {
  /** Keys were supplied (options or AUTH_SIGNING_KEYS); they are validated on first use. */
  readonly configured: boolean;
  readonly jwksEnabled: boolean;
  readonly separatePostQuantum: boolean;
  /** `subject` is asked for only when the params carry none. */
  issue(params: IssueTokenParams, subject: () => Promise<string | undefined>): Promise<string>;
  verify(token: string, options?: VerifyTokenOptions): Promise<TokenClaims | null>;
  jwks(options?: JwksOptions): Promise<JwkSet>;
}

function lifetime(value: unknown, fallback: number, name: string): number {
  return Math.floor(numberOption(value, fallback, name, true));
}

export function createTokenService(
  options: TokenOptions | undefined,
  suite: CryptoSuite,
  envKeys: string | undefined,
  defaultIssuer: string | undefined,
): TokenService {
  const source = options?.keys ?? envKeys;
  let configured: boolean;
  try {
    configured = readKeySource(source) !== null;
  } catch {
    configured = true;
  }
  let ring: Promise<KeyRing> | undefined;
  const load = (): Promise<KeyRing> => {
    ring ??= (async () => {
      const entries = readKeySource(source);
      if (!entries) {
        throw new AuthError(
          "MissingSigningKey",
          "No signing keys are configured. Generate one with generateSigningKey (import { generateSigningKey } from \"@krate/auth/tokens\"), store the private JWK in AUTH_SIGNING_KEYS (a JWK Set or an array of JWKs) or pass `tokens.keys` to defineAuth.",
          500,
        );
      }
      return loadKeyRing(entries, suite);
    })();
    // A failed load is retried by the next call.
    const attempt = ring;
    attempt.catch(() => {
      if (ring === attempt) ring = undefined;
    });
    return attempt;
  };
  const issuer = options?.issuer ?? defaultIssuer;
  const tolerance = numberOption(options?.clockTolerance, 5, "tokens.clockTolerance");
  const defaultMaxAge = lifetime(options?.maxAge, 300, "tokens.maxAge");

  return {
    configured,
    jwksEnabled: options?.jwks?.enabled !== false,
    separatePostQuantum: options?.jwks?.separatePostQuantum === true,

    async issue(params, subject) {
      const { keys } = await load();
      const signer = keys[0]!;
      const sub = params.subject ?? (await subject());
      if (typeof sub !== "string" || sub === "") {
        throw new AuthError("Unauthenticated", "issueToken() needs a subject: pass one, or call it for a signed-in user", 401);
      }
      const extra = params.claims ?? {};
      for (const name of Object.keys(extra)) {
        if (RESERVED.includes(name)) throw new AuthError("InvalidClaims", `the claim "${name}" is set by issueToken and cannot be overridden`, 400);
      }
      const maxAge = lifetime(params.maxAge, defaultMaxAge, "maxAge");
      const now = Math.floor(Date.now() / 1000);
      const audience = params.audience ?? options?.audience;
      const claims: Record<string, unknown> = { ...extra };
      if (issuer !== undefined) claims.iss = issuer;
      claims.sub = sub;
      if (audience !== undefined) claims.aud = audience;
      claims.iat = now;
      claims.nbf = now;
      claims.exp = now + maxAge;
      claims.jti = randomJti(suite);
      const signingInput = `${b64urlEncode(JSON.stringify({ alg: signer.alg, kid: signer.kid, typ: "JWT" }))}.${b64urlEncode(JSON.stringify(claims))}`;
      const signature = await signer.sign!(utf8(signingInput));
      return `${signingInput}.${b64urlEncode(signature)}`;
    },

    async verify(token, verifyOptions) {
      const { keys, algorithms } = await load();
      const jws = parseJws(token, algorithms);
      if (!jws) return null;
      if (!(await verifySignature(suite, jws, selectKeys(keys, jws)))) return null;
      return checkClaims(jws.payload, { issuer, audience: verifyOptions?.audience ?? options?.audience, clockTolerance: tolerance });
    },

    async jwks(jwksOptions) {
      const { keys } = await load();
      const pick = jwksOptions?.postQuantum;
      return {
        keys: keys
          .filter((k) => pick === undefined || k.alg.startsWith("ML-DSA") === pick)
          .map((k) => ({ ...k.publicJwk })),
      };
    },
  };
}
