import type { TokenClaims } from "./crypto.js";
import type { RateLimitResult } from "./ratelimit.js";

/** A session the Krate server verified: `x-krate-auth-session`. */
export const SESSION_HEADER = "x-krate-auth-session";
/** The rate-limited action the Krate server already counted for the client address. */
export const LIMITED_HEADER = "x-krate-auth-limited";
/** The client address the Krate server derived behind a trusted proxy. */
export const CLIENT_IP_HEADER = "x-krate-client-ip";

/**
 * What the Krate server's sidecar offers the package. It is published on
 * globalThis by the sidecar only. Without it (any other server or runtime)
 * the internal headers above mean nothing and are never read, because
 * nothing in front of the app strips a client's own copy.
 */
export interface KrateHost {
  /** The claims of a session header, when its MAC, cookie name and cookie value match. */
  openSession?(header: string, cookieName: string, rawCookie: string): { kid: string; claims: TokenClaims } | null;
  /** Counts an attempt in the server's shared limiter. */
  limit?(key: string, max: number, windowSeconds: number): Promise<RateLimitResult>;
  /** Runs a post-quantum operation natively. Rejects when it cannot. */
  crypto?(request: Record<string, unknown>): Promise<Record<string, unknown>>;
}

const HOST = Symbol.for("krate.auth.host");

export function krateHost(): KrateHost | undefined {
  const host = (globalThis as Record<symbol, unknown>)[HOST];
  return host && typeof host === "object" ? (host as KrateHost) : undefined;
}
