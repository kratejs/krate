import { AuthError, createContext, type ResolvedConfig } from "./config.js";
import { defaultCookies } from "./cookies.js";
import { secretList } from "./crypto.js";
import { readEnv } from "./env.js";
import type { ProtectRule } from "./types.js";

/** One rate-limited endpoint, relative to the base path. */
export interface LimitRoute {
  method: string;
  path: string;
  action: string;
  max: number;
}

/**
 * The part of a resolved config the Krate server can enforce itself. It
 * travels only between the sidecar and the server that started it.
 */
export interface AuthDescriptor {
  version: 1;
  enabled: boolean;
  basePath: string;
  /** AUTH_URL's origin, else null: the origin of each request. */
  origin: string | null;
  /** Why no session can be read (every protected route answers 503). */
  unavailable: string | null;
  /** Secure cookies; null when the request's scheme decides. */
  secure: boolean | null;
  cookieNames: { secure: string; plain: string };
  secrets: string[];
  /** Session cookies are the built-in encrypted tokens. */
  tokens: boolean;
  /** A verified session needs no callback or event to be let through. */
  admit: boolean;
  /** callbacks.authorized decides: nothing can be answered without it. */
  authorized: boolean;
  updateAge: number;
  signIn: string;
  errorPage: string;
  protect: ProtectRule[];
  rateLimit: { max: number; window: number } | null;
  limits: LimitRoute[];
}

const DESCRIBE = Symbol.for("krate.auth.describe");
const PROBE = Symbol.for("krate.auth.probe");
const LOADED = Symbol.for("krate.auth.loaded");

/**
 * Lets the sidecar ask a middleware or handler for its descriptor, either
 * directly or through a wrapper that only forwards the request.
 */
export function describable<T extends (request: Request) => Promise<Response | undefined>>(fn: T, getConfig: () => ResolvedConfig): T {
  (globalThis as Record<symbol, unknown>)[LOADED] = true;
  const describe = () => describeAuth(getConfig());
  const wrapped = (async (request: Request) => {
    const probe = (request as unknown as Record<symbol, unknown> | undefined)?.[PROBE];
    if (typeof probe === "function") {
      probe(describe());
      return undefined;
    }
    return fn(request);
  }) as T;
  Object.defineProperty(wrapped, DESCRIBE, { value: describe, enumerable: false });
  return wrapped;
}

function limitRoutes(config: ResolvedConfig): LimitRoute[] {
  const { max } = config.rateLimit;
  const out: LimitRoute[] = [];
  const add = (method: string, path: string, action: string, cap = max) => out.push({ method, path, action, max: Math.min(cap, max) });
  for (const p of config.providers) {
    if (p.type === "credentials") add("POST", `callback/${p.id}`, "credentials");
    else if (p.type === "email") {
      add("POST", `signin/${p.id}`, "email-start");
      add("GET", `callback/${p.id}`, "email-verify");
    } else if (p.type === "oauth" || p.type === "oidc") {
      add("POST", `signin/${p.id}`, "oauth-start");
      add("GET", `callback/${p.id}`, "oauth-callback");
      add("POST", `callback/${p.id}`, "oauth-callback");
    }
  }
  if (config.passkeys.enabled) {
    add("POST", "passkey/register/options", "passkey-register-options");
    add("POST", "passkey/register/verify", "passkey-register-verify");
    add("POST", "passkey/authenticate/options", "passkey-auth-options");
    add("POST", "passkey/authenticate/verify", "passkey-auth-verify");
  }
  if (config.twoFactor.enabled) {
    add("POST", "2fa/enable", "2fa-enable", 5);
    add("POST", "2fa/disable", "2fa-disable", 5);
    add("POST", "2fa/backup-codes", "2fa-backup", 5);
    add("POST", "2fa/verify", "2fa-verify", 5);
  }
  return out;
}

export function describeAuth(config: ResolvedConfig): AuthDescriptor {
  let unavailable: string | null = null;
  let origin: string | null = null;
  let secure = config.cookieSettings.secure ?? null;
  try {
    // The same checks a request goes through: a secret and a known origin.
    const ctx = createContext(config, new Request("http://localhost/"));
    if (readEnv("AUTH_URL", "NEXTAUTH_URL")) {
      origin = ctx.baseUrl;
      secure = ctx.secure;
    }
  } catch (err) {
    unavailable = err instanceof AuthError && err.status >= 500 ? "authentication is not configured" : "authentication unavailable";
  }
  const names = (s: boolean) => defaultCookies({ ...config.cookieSettings, secure: s }).sessionToken.name;
  const { callbacks, events, rateLimit } = config;
  return {
    version: 1,
    enabled: config.enabled,
    basePath: config.basePath,
    origin,
    unavailable,
    secure,
    cookieNames: { secure: names(true), plain: names(false) },
    secrets: secretList(config.secret),
    tokens: config.strategy === "jwt" && config.nativeTokens,
    admit: !callbacks.session && !events.session,
    authorized: Boolean(callbacks.authorized),
    updateAge: config.updateAge,
    signIn: config.pages.signIn ?? `${config.basePath}/signin`,
    errorPage: config.pages.error ?? `${config.basePath}/error`,
    protect: config.protect,
    rateLimit: rateLimit.enabled ? { max: rateLimit.max, window: rateLimit.window } : null,
    limits: rateLimit.enabled ? limitRoutes(config) : [],
  };
}
