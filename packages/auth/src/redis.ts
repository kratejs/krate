import { hex, utf8 } from "./bytes.js";
import type { RateLimitResult, RateLimitStore } from "./ratelimit.js";
import { connectRedis } from "./redis-client.js";

export type { RateLimitResult, RateLimitStore } from "./ratelimit.js";

/**
 * A connected Redis client: ioredis (`call`), node-redis (`sendCommand` and
 * `eval`), Bun's RedisClient (`send`) or @upstash/redis (`eval`).
 */
export interface RedisClientLike {
  call?: (command: string, ...args: any[]) => Promise<unknown>;
  sendCommand?: (...args: any[]) => Promise<unknown>;
  send?: (command: string, args: string[]) => Promise<unknown>;
  eval?: (...args: any[]) => Promise<unknown>;
}

export interface RedisRateLimitOptions {
  /** Your app's Redis client. */
  client?: RedisClientLike;
  /** `redis://` or `rediss://`, for runtimes with node:net, when there is no `client`. */
  url?: string;
  /** Prepended to every key. Defaults to "krate-auth:rl:". */
  prefix?: string;
  /** How long one attempt may wait for Redis before it is counted in this process. Defaults to 1000. */
  timeoutMs?: number;
}

// One step, so a crash or a race never leaves a counter without an expiry.
export const RATE_LIMIT_SCRIPT = `local n = redis.call('INCR', KEYS[1])
local ttl = redis.call('PTTL', KEYS[1])
if ttl < 0 then
  redis.call('PEXPIRE', KEYS[1], ARGV[1])
  ttl = tonumber(ARGV[1])
end
return {n, ttl}`;

type Evaluate = (key: string, windowMs: string) => Promise<unknown>;

function evaluator(client: RedisClientLike): Evaluate {
  if (typeof client.call === "function") return (key, ms) => client.call!("EVAL", RATE_LIMIT_SCRIPT, "1", key, ms);
  if (typeof client.sendCommand === "function" && typeof client.eval === "function") {
    return (key, ms) => client.eval!(RATE_LIMIT_SCRIPT, { keys: [key], arguments: [ms] });
  }
  if (typeof client.send === "function") return (key, ms) => client.send!("EVAL", [RATE_LIMIT_SCRIPT, "1", key, ms]);
  if (typeof client.eval === "function") return (key, ms) => client.eval!(RATE_LIMIT_SCRIPT, [key], [ms]);
  throw new Error("redisRateLimitStore: the client has none of call(), eval() and send(); pass an ioredis, node-redis, Bun or Upstash client, or a url");
}

async function withTimeout<T>(work: Promise<T>, ms: number): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`redis did not answer within ${ms}ms`)), ms);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Counts sign-in attempts in Redis, so every worker and instance shares one
 * limit. Keys are hashed: no email or address is stored.
 */
export function redisRateLimitStore(options: RedisRateLimitOptions): RateLimitStore {
  const { client, url, prefix = "krate-auth:rl:", timeoutMs = 1000 } = options;
  if (!client && !url) throw new Error("redisRateLimitStore needs a client or a url");
  const run = evaluator(client ?? connectRedis(url!, timeoutMs));
  return {
    async consume(key: string, max: number, windowSeconds: number): Promise<RateLimitResult> {
      const digest = hex(new Uint8Array(await globalThis.crypto.subtle.digest("SHA-256", utf8(key) as Uint8Array<ArrayBuffer>)));
      const windowMs = Math.max(1, Math.round(windowSeconds * 1000));
      const reply = await withTimeout(run(prefix + digest, String(windowMs)), timeoutMs);
      const [count, ttl] = Array.isArray(reply) ? reply.map(Number) : [];
      if (!Number.isFinite(count) || !Number.isFinite(ttl)) throw new Error("unexpected reply from redis");
      if (count! <= max) return { allowed: true, retryAfter: 0 };
      return { allowed: false, retryAfter: Math.max(1, Math.ceil(ttl! / 1000)) };
    },
  };
}
