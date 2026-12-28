import { AuthError, createContext, type ResolvedConfig } from "./config.js";
import { ResponseCookies } from "./cookies.js";
import { matchesPath } from "./match.js";
import { describable } from "./native.js";
import { readSession } from "./session.js";
import type { ProtectRule, Session } from "./types.js";

export type AuthMiddleware = (request: Request) => Promise<Response | undefined>;

/** The request an `auth((req) => ...)` handler receives: the session is on `req.auth`. */
export type AuthRequest = Request & { auth: Session | null; nextUrl: URL };
export type AuthWrappedHandler = (request: AuthRequest, ...rest: any[]) => Response | undefined | void | Promise<Response | undefined | void>;

// Auth.js callbacks read request.nextUrl (NextRequest). Krate's server already
// adds it to middleware and route requests; a plain Request gets a URL.
function withNextUrl(request: Request): Request {
  if (!("nextUrl" in request)) {
    try {
      const url = new URL(request.url) as URL & { clone?: () => URL };
      url.clone = () => new URL(url.href);
      Object.defineProperty(request, "nextUrl", { value: url, enumerable: false, configurable: true });
    } catch {
      // a request whose URL cannot be parsed has no nextUrl
    }
  }
  return request;
}

function wantsJson(request: Request, pathname: string): boolean {
  return pathname.startsWith("/api/") || (request.headers.get("accept") ?? "").includes("application/json");
}

function deny(request: Request, url: URL, status: number, message: string): Response {
  if (wantsJson(request, url.pathname)) return Response.json({ error: message }, { status, headers: { "cache-control": "no-store" } });
  return new Response(message, { status, headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" } });
}

function signInRedirect(config: ResolvedConfig, request: Request, url: URL, target?: string): Response {
  const base = target ?? config.pages.signIn ?? `${config.basePath}/signin`;
  const location = new URL(base, url.origin);
  location.searchParams.set("callbackUrl", url.pathname + url.search);
  return new Response(null, { status: 302, headers: { location: location.toString(), "cache-control": "no-store" } });
}

function findRule(rules: ProtectRule[], pathname: string): ProtectRule | undefined {
  return rules.find((rule) => matchesPath(rule.source, pathname));
}

function passThrough(jar: ResponseCookies): Response | undefined {
  const entries = jar.list();
  if (entries.length === 0) return undefined;
  const headers = new Headers({ "x-middleware-next": "1" });
  jar.apply(headers);
  return new Response(null, { headers });
}

function isSignInPage(config: ResolvedConfig, url: URL): boolean {
  const page = config.pages.signIn ?? `${config.basePath}/signin`;
  try {
    return new URL(page, url.origin).pathname === url.pathname;
  } catch {
    return false;
  }
}

// The wrapper form of Auth.js middleware and route handlers,
// `auth((req) => ...)`: the session is read and the authorized callback runs;
// a Response from the callback answers the request, otherwise the handler runs
// with the session on req.auth (as in Auth.js, a false from the callback does
// not redirect here: the handler decides).
export function wrapHandler(getConfig: () => ResolvedConfig, handler: AuthWrappedHandler) {
  return async (request: Request, ...rest: any[]): Promise<Response | undefined> => {
    const config = getConfig();
    withNextUrl(request);
    const jar = new ResponseCookies();
    let session: Session | null = null;
    if (config.enabled) {
      try {
        session = (await readSession(createContext(config, request), jar)).session;
      } catch (err) {
        config.logger.error("MiddlewareSessionError", err);
        return deny(request, new URL(request.url), 503, "authentication unavailable");
      }
      const authorized = config.callbacks.authorized;
      if (authorized) {
        const decision = await authorized({ request, auth: session });
        if (decision instanceof Response) return withCookies(decision, jar);
      }
    }
    Object.defineProperty(request, "auth", { value: session, enumerable: false, configurable: true });
    const out = await handler(request as AuthRequest, ...rest);
    if (out instanceof Response) return withCookies(out, jar);
    return passThrough(jar);
  };
}

// Adds the refreshed session cookies to a response the app built.
function withCookies(response: Response, jar: ResponseCookies): Response {
  if (jar.list().length === 0) return response;
  try {
    jar.apply(response.headers);
    return response;
  } catch {
    // immutable headers (Response.redirect): copy the response
    const copy = new Response(response.body, response);
    jar.apply(copy.headers);
    return copy;
  }
}

export function createMiddleware(getConfig: () => ResolvedConfig): AuthMiddleware {
  return describable(async (request: Request): Promise<Response | undefined> => {
    withNextUrl(request);
    const config = getConfig();
    if (!config.enabled) return undefined;
    const url = new URL(request.url);
    const base = config.basePath.replace(/\/+$/, "");
    if (url.pathname === base || url.pathname.startsWith(base + "/")) return undefined;

    const rule = findRule(config.protect, url.pathname);
    const authorized = config.callbacks.authorized;
    if (!rule && !authorized) return undefined;

    let session: Session | null = null;
    const jar = new ResponseCookies();
    try {
      const ctx = createContext(config, request);
      session = (await readSession(ctx, jar)).session;
    } catch (err) {
      if (err instanceof AuthError && err.status >= 500) {
        config.logger.error("MiddlewareConfigError", err.message);
        return deny(request, url, 503, "authentication is not configured");
      }
      config.logger.error("MiddlewareSessionError", err);
      return deny(request, url, 503, "authentication unavailable");
    }

    if (authorized) {
      let decision: boolean | Response | undefined | void;
      try {
        decision = await authorized({ request, auth: session });
      } catch (err) {
        config.logger.error("AuthorizedCallbackError", err);
        return deny(request, url, 503, "authentication unavailable");
      }
      if (decision instanceof Response) return withCookies(decision, jar);
      if (decision === false && !rule && isSignInPage(config, url)) return passThrough(jar);
      if (decision === false) return rule?.redirect || !wantsJson(request, url.pathname) ? signInRedirect(config, request, url, rule?.redirect) : deny(request, url, rule?.status ?? 401, "unauthorized");
    }

    if (!rule) return passThrough(jar);

    if (!session) {
      if (rule.redirect) return signInRedirect(config, request, url, rule.redirect);
      if (rule.status) return deny(request, url, rule.status, rule.status === 404 ? "not found" : rule.status === 403 ? "forbidden" : "unauthorized");
      if (wantsJson(request, url.pathname)) return deny(request, url, 401, "unauthorized");
      return signInRedirect(config, request, url);
    }

    if (rule.roles && rule.roles.length > 0) {
      const role = session.user.role;
      if (!role || !rule.roles.includes(role)) {
        return deny(request, url, rule.status === 404 ? 404 : 403, rule.status === 404 ? "not found" : "forbidden");
      }
    }
    return passThrough(jar);
  }, getConfig);
}
