import type { Awaitable } from "./crypto/types.js";
import { CLIENT_IP_HEADER, krateHost } from "./host.js";

export interface RateLimitResult {
  allowed: boolean;
  /** Seconds until the window ends; 0 when allowed. */
  retryAfter: number;
}

/**
 * Where attempts are counted. `consume` records one attempt under `key` and
 * reports whether it is within `max` per window. Use a shared store (see
 * "@krate/auth/redis") when more than one process serves the app.
 */
export interface RateLimitStore {
  consume(key: string, max: number, windowSeconds: number): Awaitable<RateLimitResult>;
}

interface Bucket {
  count: number;
  reset: number;
}

const buckets = new Map<string, Bucket>();
let lastSweep = 0;

export function clientIp(request: Request): string {
  // Behind a trusted proxy the last X-Forwarded-For entry is the proxy; the
  // Krate server says which one is the client.
  const fromHost = krateHost() ? request.headers.get(CLIENT_IP_HEADER) : null;
  if (fromHost) return fromHost;
  const forwarded = request.headers.get("x-forwarded-for");
  if (forwarded) {
    const parts = forwarded.split(",").map((p) => p.trim()).filter(Boolean);
    if (parts.length > 0) return parts[parts.length - 1]!;
  }
  return request.headers.get("x-real-ip") ?? "unknown";
}

export function consume(key: string, max: number, windowSeconds: number, now = Date.now()): RateLimitResult {
  if (now - lastSweep > 60_000) {
    lastSweep = now;
    for (const [k, b] of buckets) if (b.reset <= now) buckets.delete(k);
  }
  const existing = buckets.get(key);
  if (!existing || existing.reset <= now) {
    buckets.set(key, { count: 1, reset: now + windowSeconds * 1000 });
    return { allowed: true, retryAfter: 0 };
  }
  existing.count++;
  if (existing.count > max) return { allowed: false, retryAfter: Math.max(1, Math.ceil((existing.reset - now) / 1000)) };
  return { allowed: true, retryAfter: 0 };
}

/**
 * Counts in the configured store, else in the Krate server's limiter, else in
 * this process. A store that fails never lifts the limit: the attempt is
 * counted in this process instead.
 */
export async function consumeShared(store: RateLimitStore | undefined, key: string, max: number, windowSeconds: number, onError?: (err: unknown) => void): Promise<RateLimitResult> {
  const host = krateHost();
  try {
    if (store) return await store.consume(key, max, windowSeconds);
    if (host?.limit) return await host.limit(key, max, windowSeconds);
  } catch (err) {
    onError?.(err);
  }
  return consume(key, max, windowSeconds);
}

export function resetRateLimits(): void {
  buckets.clear();
}
