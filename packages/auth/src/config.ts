import { defaultCookies, type CookieSet } from "./cookies.js";
import { createCryptoSuite, standardCrypto } from "./crypto/suite.js";
import { AEAD_ALGS, HASH_ALGS, SIGNATURE_ALGS, type CryptoSuite, type SignatureAlg } from "./crypto/types.js";
import { decodeToken, encodeToken, secretList, type Secret } from "./crypto.js";
import { AuthError } from "./errors.js";
import { randomId } from "./bytes.js";
import { isProduction, readEnv } from "./env.js";
import { createAccountSealer, type AccountSealer } from "./accounts.js";
import type { RateLimitStore } from "./ratelimit.js";
import { createTokenService, type TokenService } from "./tokens/service.js";
import { resolveDeclarativeProvider } from "./providers/registry.js";
import type {
  Adapter,
  AuthOptions,
  Callbacks,
  DeclarativeConfig,
  Events,
  Logger,
  PagesOptions,
  PasskeyOptions,
  Provider,
  ProtectRule,
  TwoFactorOptions,
} from "./types.js";

const CLASSICAL_SIGNATURES = ["ES256", "EdDSA", "RS256"] as const;
const DEFAULT_PASSKEY_ALGORITHMS: readonly SignatureAlg[] = CLASSICAL_SIGNATURES;

function resolvePasskeyAlgorithms(configured: unknown, suite: CryptoSuite): SignatureAlg[] {
  if (configured === undefined) return [...DEFAULT_PASSKEY_ALGORITHMS];
  const bad = (message: string) => new AuthError("Configuration", `passkeys.algorithms ${message}`, 500);
  if (!Array.isArray(configured) || configured.length === 0) throw bad("must be a non-empty array");
  const seen = new Set<string>();
  for (const alg of configured) {
    if (!SIGNATURE_ALGS.includes(alg)) throw bad(`contains the unknown algorithm ${JSON.stringify(alg)}; use one of ${SIGNATURE_ALGS.join(", ")}`);
    if (seen.has(alg)) throw bad(`lists "${alg}" more than once`);
    seen.add(alg);
    try {
      suite.signature(alg);
    } catch (err) {
      if (err instanceof AuthError) throw new AuthError(err.code, `passkeys.algorithms includes "${alg}". ${err.message}`, err.status);
      throw err;
    }
  }
  return [...configured];
}

declare global {
  var __KRATE_AUTH_CONFIG__: DeclarativeConfig | null | undefined;
}

export { AuthError };

export interface ResolvedConfig {
  secret: Secret;
  providers: Provider[];
  adapter?: Adapter;
  basePath: string;
  trustHost: boolean;
  debug: boolean;
  logger: Logger;
  crypto: CryptoSuite;
  tokens: TokenService;
  accounts: AccountSealer;
  strategy: "jwt" | "database";
  maxAge: number;
  updateAge: number;
  jwtMaxAge: number;
  generateSessionToken: () => string;
  encode: (params: { token: Record<string, unknown>; secret: Secret; salt: string; maxAge?: number }) => Promise<string>;
  decode: (params: { token?: string; secret: Secret; salt: string }) => Promise<Record<string, unknown> | null>;
  /** Session tokens are read by the built-in decoder with standard cryptography, so the Krate server can read them too. */
  nativeTokens: boolean;
  pages: PagesOptions;
  callbacks: Callbacks;
  events: Events;
  cookieSettings: { prefix?: string; secure?: boolean; sameSite?: "lax" | "strict" | "none"; domain?: string };
  twoFactor: Required<Pick<TwoFactorOptions, "enabled" | "required" | "digits" | "period" | "algorithm" | "window" | "backupCodes">> & { issuer: string };
  passkeys: PasskeyOptions & { enabled: boolean; userVerification: "required" | "preferred" | "discouraged"; residentKey: "required" | "preferred" | "discouraged"; attestation: "none" | "indirect" | "direct" | "enterprise"; timeout: number; algorithms: SignatureAlg[] };
  protect: ProtectRule[];
  rateLimit: { enabled: boolean; max: number; window: number; store?: RateLimitStore };
  redirects: { signedIn?: string; signedOut?: string; allowed: string[] };
  linking: { automatic: boolean };
  enabled: boolean;
}

export interface RequestContext {
  config: ResolvedConfig;
  request: Request;
  url: URL;
  baseUrl: string;
  secure: boolean;
  cookies: CookieSet;
  secrets: string[];
  secret: string;
}

function makeLogger(debug: boolean, custom?: Partial<Logger>): Logger {
  const noop = () => {};
  const base: Logger = {
    debug: debug ? (code, meta) => console.log(`[auth][debug] ${code}`, meta ?? "") : noop,
    warn: (code, meta) => console.warn(`[auth][warn] ${code}`, meta ?? ""),
    error: (code, meta) => console.error(`[auth][error] ${code}`, meta ?? ""),
  };
  return { ...base, ...custom };
}

export function readDeclarative(): DeclarativeConfig {
  const injected = globalThis.__KRATE_AUTH_CONFIG__;
  return injected && typeof injected === "object" ? injected : {};
}

function mergeObject<T extends object>(base: T | undefined, over: T | undefined): T {
  return { ...base, ...over } as T;
}

function tokenIssuer(configured: string | undefined): string | undefined {
  if (configured) return configured;
  const url = readEnv("AUTH_URL", "NEXTAUTH_URL");
  if (!url) return undefined;
  try {
    return new URL(url).origin;
  } catch {
    return undefined;
  }
}

export function resolveConfig(options: AuthOptions = {}, declarative: DeclarativeConfig = readDeclarative()): ResolvedConfig {
  const secret: Secret | undefined = options.secret ?? readEnv("AUTH_SECRET", "NEXTAUTH_SECRET");
  const debug = options.debug ?? declarative.debug ?? readEnv("AUTH_DEBUG") === "true";
  const logger = makeLogger(debug, options.logger);
  if (secretList(secret).some((s) => s.length < 32)) {
    logger.warn("WeakSecret", { message: "AUTH_SECRET is shorter than 32 characters; generate one with `openssl rand -base64 33`" });
  }
  const suite = createCryptoSuite(options.crypto?.providers ?? []);
  if (debug) {
    const served: Record<string, string | undefined> = {};
    for (const [kind, algs] of [
      ["hash", HASH_ALGS],
      ["aead", AEAD_ALGS],
      ["signature", CLASSICAL_SIGNATURES],
    ] as const) {
      for (const alg of algs) served[`${kind}:${alg}`] = suite.providerFor(kind, alg);
    }
    logger.debug("CryptoProviders", served);
  }

  // Auth.js lets an app list a provider factory without calling it.
  const programmatic = (options.providers ?? []).map((p) => (typeof p === "function" ? p() : p));
  const taken = new Set(programmatic.map((p) => p.id));
  const fromConfig: Provider[] = [];
  for (const decl of declarative.providers ?? []) {
    if (decl.enabled === false || taken.has(decl.id)) continue;
    const resolved = resolveDeclarativeProvider(decl);
    if (resolved) fromConfig.push(resolved);
    else logger.warn("UnknownProvider", { id: decl.id });
  }
  const providers = [...fromConfig, ...programmatic];

  const adapter = options.adapter as Adapter | undefined;
  const strategy = options.session?.strategy ?? declarative.session?.strategy ?? (adapter ? "database" : "jwt");
  const maxAge = options.session?.maxAge ?? declarative.session?.maxAge ?? 30 * 24 * 60 * 60;
  const updateAge = options.session?.updateAge ?? declarative.session?.updateAge ?? 24 * 60 * 60;

  const tf = mergeObject<TwoFactorOptions>(declarative.twoFactor, options.twoFactor);
  const pk = mergeObject<PasskeyOptions>(declarative.passkeys, options.passkeys);
  const passkeyAlgorithms = resolvePasskeyAlgorithms(pk.algorithms, suite);
  const rl = mergeObject(declarative.rateLimit, options.rateLimit);
  const redirects = mergeObject(declarative.redirects, options.redirects);

  return {
    secret: secret ?? "",
    providers,
    adapter,
    basePath: options.basePath ?? declarative.basePath ?? "/api/auth",
    trustHost: options.trustHost ?? declarative.trustHost ?? readEnv("AUTH_TRUST_HOST") === "true",
    debug,
    logger,
    crypto: suite,
    tokens: createTokenService(options.tokens, suite, readEnv("AUTH_SIGNING_KEYS"), tokenIssuer(options.tokens?.issuer)),
    accounts: createAccountSealer(options.accounts, suite, () => secret ?? ""),
    strategy,
    maxAge,
    updateAge,
    jwtMaxAge: options.jwt?.maxAge ?? maxAge,
    generateSessionToken: options.session?.generateSessionToken ?? (() => randomId(suite.randomBytes)),
    encode: async (p) => (options.jwt?.encode ? options.jwt.encode({ ...p, token: p.token }) : encodeToken({ crypto: suite, token: p.token, secret: p.secret, salt: p.salt, maxAge: p.maxAge })),
    decode: async (p) => (options.jwt?.decode ? options.jwt.decode(p) : decodeToken({ crypto: suite, token: p.token, secret: p.secret, salt: p.salt })),
    nativeTokens: !options.jwt?.decode && standardCrypto(suite),
    pages: mergeObject(declarative.pages, options.pages),
    callbacks: options.callbacks ?? {},
    events: options.events ?? {},
    cookieSettings: mergeObject(declarative.cookies, options.cookies),
    twoFactor: {
      enabled: tf.enabled ?? false,
      required: tf.required ?? false,
      issuer: tf.issuer ?? "Krate",
      digits: tf.digits ?? 6,
      period: tf.period ?? 30,
      algorithm: (tf.algorithm?.toUpperCase() as "SHA1" | "SHA256" | "SHA512" | undefined) ?? "SHA1",
      window: tf.window ?? 1,
      backupCodes: tf.backupCodes ?? 10,
    },
    passkeys: {
      ...pk,
      enabled: pk.enabled ?? providers.some((p) => p.type === "passkey"),
      userVerification: pk.userVerification ?? "preferred",
      residentKey: pk.residentKey ?? "required",
      attestation: pk.attestation ?? "none",
      timeout: pk.timeout ?? 60000,
      algorithms: passkeyAlgorithms,
    },
    protect: [...(declarative.protect ?? []), ...(options.protect ?? [])],
    rateLimit: { enabled: rl.enabled ?? true, max: rl.max ?? 20, window: rl.window ?? 60, store: options.rateLimit?.store },
    redirects: { signedIn: redirects.signedIn, signedOut: redirects.signedOut, allowed: redirects.allowed ?? [] },
    linking: { automatic: options.linking?.automatic ?? declarative.linking?.automatic ?? false },
    enabled: options.enabled ?? declarative.enabled ?? true,
  };
}

export function createContext(config: ResolvedConfig, request: Request): RequestContext {
  const url = new URL(request.url);
  const secrets = secretList(config.secret);
  if (secrets.length === 0) {
    throw new AuthError("MissingSecret", "Set AUTH_SECRET (openssl rand -base64 33) or pass `secret` to defineAuth", 500);
  }
  const configured = readEnv("AUTH_URL", "NEXTAUTH_URL");
  let origin: string;
  if (configured) {
    origin = new URL(configured).origin;
  } else if (config.trustHost || !isProduction()) {
    origin = url.origin;
  } else {
    throw new AuthError("UntrustedHost", "Set AUTH_URL, or trustHost / AUTH_TRUST_HOST=true behind a trusted proxy", 500);
  }
  const secure = config.cookieSettings.secure ?? origin.startsWith("https://");
  return {
    config,
    request,
    url,
    baseUrl: origin,
    secure,
    cookies: defaultCookies({ ...config.cookieSettings, secure }),
    secrets,
    secret: secrets[0]!,
  };
}
