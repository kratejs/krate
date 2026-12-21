import { AuthError, createContext, readDeclarative, resolveConfig, type ResolvedConfig } from "./config.js";
import { handleAuth } from "./handler.js";
import { createMiddleware, wrapHandler, type AuthMiddleware, type AuthWrappedHandler } from "./middleware.js";
import { describable } from "./native.js";
import { scopedSession, serverSignIn, serverSignOut, type SignInOptions, type SignOutOptions } from "./server.js";
import { readSession } from "./session.js";
import type { IssueTokenParams, JwkSet, JwksOptions, TokenClaims, VerifyTokenOptions } from "./tokens/types.js";
import type { AccountTokenSource } from "./accounts.js";
import type { AuthOptions, Session } from "./types.js";

export interface AuthInstance {
  handlers: { GET: (request: Request) => Promise<Response>; POST: (request: Request) => Promise<Response> };
  GET: (request: Request) => Promise<Response>;
  POST: (request: Request) => Promise<Response>;
  /** The session of a Request, or of the current request scope when called with no argument. */
  auth: {
    (): Promise<Session | null>;
    (request: Request): Promise<Session | null>;
    /**
     * The Auth.js wrapper form, `export default auth((req) => ...)`: runs the
     * authorized callback, then the handler with the session on `req.auth`.
     */
    (handler: AuthWrappedHandler): (request: Request, ...rest: any[]) => Promise<Response | undefined>;
    /** The same middleware as the instance's, so a destructured `auth` can protect routes too. */
    readonly middleware: AuthMiddleware;
  };
  /**
   * Server-side sign-in for server actions and route handlers; redirects like the form POST.
   * Takes the fields as an object or as the FormData of a form action. A failed sign-in
   * throws an AuthError (`error.type === "CredentialsSignin"` for bad credentials).
   */
  signIn: (provider?: string, options?: SignInOptions | FormData, authorizationParams?: Record<string, string>) => Promise<string | undefined>;
  /** Server-side sign-out for server actions and route handlers. */
  signOut: (options?: SignOutOptions) => Promise<string | undefined>;
  /**
   * A short-lived signed token (JWS) that other services verify with the public keys from
   * `jwks()`. Without `subject` it uses the signed-in user of the current request scope and
   * throws an AuthError "Unauthenticated" (401) when there is none. Needs `tokens.keys` or
   * AUTH_SIGNING_KEYS; see generateSigningKey in "@krate/auth/tokens".
   */
  issueToken: (params?: IssueTokenParams) => Promise<string>;
  /** Verifies a token with this instance's keys. Resolves null for any invalid token. */
  verifyToken: (token: string, options?: VerifyTokenOptions) => Promise<TokenClaims | null>;
  /** The public JWK Set, the same one `GET {basePath}/jwks` serves. */
  jwks: (options?: JwksOptions) => Promise<JwkSet>;
  /**
   * Reads `account[field]` from an adapter account row written under `accounts.sealTokens`. A
   * value is bound to its provider, providerAccountId and field, so one copied from another row
   * or column resolves null. Values that were never sealed come back unchanged unless
   * `accounts.requireSealed` is set (then null); a sealed value that cannot be opened resolves
   * null. Throws an AuthError "MissingUnsealKey" for a value sealed to a public key when
   * `accounts.unsealKey` is unset.
   */
  openAccountToken: (
    account: AccountTokenSource | null | undefined,
    field: "access_token" | "refresh_token" | "id_token",
  ) => Promise<string | null>;
  middleware: AuthMiddleware;
  config: () => ResolvedConfig;
}

async function sessionSubject(config: ResolvedConfig): Promise<string | undefined> {
  try {
    return (await scopedSession(config))?.user.id;
  } catch (err) {
    if (err instanceof AuthError && err.code === "Configuration") {
      throw new AuthError("Configuration", "issueToken() with no subject needs a request scope: call it in a server action, a route handler or a server component, or pass `subject`", 500);
    }
    throw err;
  }
}

/** Options, or a function that returns them on first use (nothing connects at import time). */
export function defineAuth(options: AuthOptions | (() => AuthOptions) = {}): AuthInstance {
  let resolved: ResolvedConfig | null = null;
  const config = () => (resolved ??= resolveConfig(typeof options === "function" ? options() : options, readDeclarative()));
  const handle = describable((request: Request) => handleAuth(request, config()), () => instance.config());
  const middleware = createMiddleware(() => instance.config());
  const authFn = (request?: Request | AuthWrappedHandler): any => {
    if (typeof request === "function") return wrapHandler(() => instance.config(), request);
    return (async () => {
      const cfg = config();
      if (!request) return scopedSession(cfg);
      const ctx = createContext(cfg, request);
      const state = await readSession(ctx);
      return state.session;
    })();
  };
  Object.defineProperty(authFn, "middleware", { value: middleware, enumerable: false });
  const instance: AuthInstance = {
    handlers: { GET: handle, POST: handle },
    GET: handle,
    POST: handle,
    auth: authFn as AuthInstance["auth"],
    signIn: (provider, signInOptions, authorizationParams) => serverSignIn(config(), provider, signInOptions, authorizationParams),
    signOut: (signOutOptions) => serverSignOut(config(), signOutOptions),
    issueToken: (params) => config().tokens.issue(params ?? {}, () => sessionSubject(config())),
    verifyToken: (token, verifyOptions) => config().tokens.verify(token, verifyOptions),
    jwks: (jwksOptions) => config().tokens.jwks(jwksOptions),
    openAccountToken: (account, field) => config().accounts.open(account, field),
    middleware,
    config,
  };
  return instance;
}

export { AuthError };
export { createMiddleware, type AuthMiddleware, type AuthRequest, type AuthWrappedHandler } from "./middleware.js";
export type { SignInOptions, SignOutOptions } from "./server.js";
export { matchesPath } from "./match.js";
export { MemoryAdapter, createMemoryStore } from "./adapters/memory.js";
export * from "./providers/catalog.js";
export { credentials } from "./providers/credentials.js";
export { email, resend, defaultNormalizeIdentifier } from "./providers/email.js";
export { passkey } from "./providers/passkey.js";
export { genericOAuth, defineOAuthProvider } from "./providers/oauth.js";
export { appleClientSecret } from "./providers/apple-secret.js";
export type { ResolvedConfig } from "./config.js";
export type { RateLimitResult, RateLimitStore } from "./ratelimit.js";
export { createCryptoSuite } from "./crypto/suite.js";
export type { AccountOptions, AccountTokenField, AccountTokenSource } from "./accounts.js";
export type { KemPrivateKey, KemPublicKey } from "./seal-core.js";
export { generateSigningKey } from "./tokens/generate.js";
export type {
  GenerateSigningKeyOptions,
  IssueTokenParams,
  JsonWebKeyLike,
  JwkSet,
  JwksOptions,
  SigningKeyPair,
  TokenAlg,
  TokenOptions,
  TokenVerifierOptions,
  VerifyTokenOptions,
} from "./tokens/types.js";
export type {
  Aead,
  AeadAlg,
  ClassicalSignatureAlg,
  CryptoOptions,
  CryptoProvider,
  CryptoSuite,
  ExternalSigner,
  Hash,
  HashAlg,
  Kem,
  KemAlg,
  KeyPair,
  PostQuantumSignatureAlg,
  SignatureAlg,
  SignatureScheme,
} from "./crypto/types.js";
export * from "./types.js";
