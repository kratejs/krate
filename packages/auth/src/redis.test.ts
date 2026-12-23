import { createServer, type Server, type Socket } from "node:net";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { credentials } from "./providers/credentials";
import { resetRateLimits } from "./ratelimit";
import { parseReply } from "./redis-client";
import { RATE_LIMIT_SCRIPT, redisRateLimitStore } from "./redis";
import { makeClient } from "./test-utils";

/** The script's effect on one Redis. */
class FakeRedis {
  data = new Map<string, { n: number; expires: number }>();
  now = 0;
  eval(script: string, key: string, windowMs: string): [number, number] {
    if (script !== RATE_LIMIT_SCRIPT) throw new Error("not the rate limit script");
    let e = this.data.get(key);
    if (!e || e.expires <= this.now) this.data.set(key, (e = { n: 0, expires: this.now + Number(windowMs) }));
    e.n++;
    return [e.n, e.expires - this.now];
  }
}

beforeEach(() => resetRateLimits());

describe("redis clients", () => {
  const clients = {
    ioredis: (r: FakeRedis) => ({ call: async (cmd: string, script: string, n: string, key: string, ms: string) => (expect([cmd, n]).toEqual(["EVAL", "1"]), r.eval(script, key, ms)), sendCommand: async () => { throw new Error("takes a Command"); } }),
    "node-redis": (r: FakeRedis) => ({ sendCommand: async () => { throw new Error("not used"); }, eval: async (script: string, o: { keys: string[]; arguments: string[] }) => r.eval(script, o.keys[0]!, o.arguments[0]!) }),
    bun: (r: FakeRedis) => ({ send: async (_cmd: string, a: string[]) => r.eval(a[0]!, a[2]!, a[3]!) }),
    upstash: (r: FakeRedis) => ({ eval: async (script: string, keys: string[], args: string[]) => r.eval(script, keys[0]!, args[0]!).map(String) }),
  };
  for (const [name, make] of Object.entries(clients)) {
    it(`${name} shares one count between instances`, async () => {
      const redis = new FakeRedis();
      const [a, b] = [redisRateLimitStore({ client: make(redis) }), redisRateLimitStore({ client: make(redis) })];
      expect(await a!.consume("credentials:id:a@x.test", 2, 60)).toEqual({ allowed: true, retryAfter: 0 });
      expect((await b!.consume("credentials:id:a@x.test", 2, 60)).allowed).toBe(true);
      redis.now = 500;
      expect(await a!.consume("credentials:id:a@x.test", 2, 60)).toEqual({ allowed: false, retryAfter: 60 });
      expect((await a!.consume("credentials:id:b@x.test", 2, 60)).allowed).toBe(true);
      redis.now = 60_000;
      expect((await a!.consume("credentials:id:a@x.test", 2, 60)).allowed).toBe(true);
      for (const key of redis.data.keys()) expect(key).toMatch(/^krate-auth:rl:[0-9a-f]{64}$/);
    });
  }

  it("refuses options it cannot use", () => {
    expect(() => redisRateLimitStore({})).toThrow(/client or a url/);
    expect(() => redisRateLimitStore({ client: {} })).toThrow(/ioredis/);
    expect(() => redisRateLimitStore({ url: "http://x" })).toThrow(/unsupported scheme/);
    expect(() => redisRateLimitStore({ url: "redis://x/one" })).toThrow(/number/);
    expect(() => redisRateLimitStore({ url: "redis://:hunter2@:bad" })).toThrow(/^(?!.*hunter2)/);
  });

  it("rejects a slow or odd reply", async () => {
    await expect(redisRateLimitStore({ client: { call: () => new Promise(() => {}) }, timeoutMs: 20 }).consume("k", 1, 60)).rejects.toThrow(/20ms/);
    await expect(redisRateLimitStore({ client: { call: async () => "OK" } }).consume("k", 1, 60)).rejects.toThrow(/unexpected/);
  });
});

describe("redis over a url", () => {
  // Longer than a busy machine takes for an answer.
  const timeoutMs = 30_000;
  let server: Server;
  let sockets: Socket[];
  let commands: string[][];
  let redis: FakeRedis;
  let answer: ((args: string[]) => string | null) | undefined;

  const listen = () => new Promise<number>((ok) => server.listen(0, "127.0.0.1", () => ok((server.address() as { port: number }).port)));
  beforeEach(() => {
    sockets = [];
    commands = [];
    redis = new FakeRedis();
    answer = undefined;
    server = createServer((s) => {
      sockets.push(s);
      let buf: Buffer = Buffer.alloc(0);
      s.on("error", () => {});
      s.on("data", (d) => {
        buf = Buffer.concat([buf, d]);
        while (buf.length) {
          const r = parseReply(buf);
          if (typeof r !== "object") return;
          buf = buf.subarray(r.next);
          const args = r.value as string[];
          commands.push(args);
          const custom = answer?.(args);
          if (custom === null) continue;
          if (custom !== undefined) s.write(custom);
          else if (args[0] === "EVAL") {
            const [n, ttl] = redis.eval(args[1]!, args[3]!, args[4]!);
            // In two writes, as a network may deliver it.
            s.write(`*2\r\n:${n}\r`);
            setTimeout(() => s.write(`\n:${ttl}\r\n`), 2);
          } else s.write("+OK\r\n");
        }
      });
    });
  });
  afterEach(() => {
    for (const s of sockets) s.destroy();
    return new Promise((ok) => server.close(ok));
  });

  it("authenticates, picks the database and keeps one connection", async () => {
    const store = redisRateLimitStore({ url: `redis://app:p%40ss@127.0.0.1:${await listen()}/2`, prefix: "p:", timeoutMs });
    const first = await store.consume("k", 3, 60);
    expect(first).toEqual({ allowed: true, retryAfter: 0 });
    for (let i = 0; i < 3; i++) await store.consume("k", 3, 60);
    expect((await store.consume("k", 3, 60)).allowed).toBe(false);
    expect(commands.slice(0, 2)).toEqual([["AUTH", "app", "p@ss"], ["SELECT", "2"]]);
    expect(commands[2]![3]).toMatch(/^p:/);
    expect(sockets).toHaveLength(1);
  });

  it("counts attempts made at the same time", async () => {
    // One write per reply here, so that replies cannot interleave.
    answer = (a) => (a[0] === "EVAL" ? redis.eval(a[1]!, a[3]!, a[4]!).reduce((s, n) => `${s}:${n}\r\n`, "*2\r\n") : undefined!);
    const store = redisRateLimitStore({ url: `redis://127.0.0.1:${await listen()}`, timeoutMs });
    const all = await Promise.all(Array.from({ length: 20 }, () => store.consume("k", 5, 60)));
    expect(all.filter((r) => r.allowed)).toHaveLength(5);
    expect(sockets).toHaveLength(1);
  });

  it("connects again after a lost connection and after an error", async () => {
    const store = redisRateLimitStore({ url: `redis://:pw@127.0.0.1:${await listen()}`, timeoutMs: 3000 });
    answer = (a) => (a[0] === "AUTH" ? "-WRONGPASS no\r\n" : undefined!);
    await expect(store.consume("k", 5, 60)).rejects.toThrow(/WRONGPASS/);
    answer = undefined;
    expect((await store.consume("k", 5, 60)).allowed).toBe(true);
    for (const s of sockets) s.destroy();
    // Until the store has heard of it, an attempt may still go to the old one.
    await vi.waitFor(async () => expect((await store.consume("k", 50, 60)).allowed).toBe(true), { timeout: 30_000 });
    // A reply that never comes does not hold the next attempt.
    answer = () => null;
    await expect(store.consume("k", 5, 60)).rejects.toThrow(/3000ms/);
    answer = undefined;
    await vi.waitFor(async () => expect((await store.consume("k", 50, 60)).allowed).toBe(true), { timeout: 30_000 });
  });

  it("limits sign-in across two instances of an app, with Redis up or down", async () => {
    const url = `redis://127.0.0.1:${await listen()}`;
    const warn = vi.fn();
    const app = () => makeClient({ providers: [credentials({ authorize: async () => null })], rateLimit: { max: 2, store: redisRateLimitStore({ url, timeoutMs }) }, logger: { warn } });
    const [a, b] = [app(), app()];
    const attempt = async (c: typeof a, email: string) => (await c!.post("/api/auth/callback/credentials", { email, password: "x" }, { json: true })).status;
    expect(await attempt(a, "1@x.test")).not.toBe(429);
    expect(await attempt(b, "2@x.test")).not.toBe(429);
    expect(await attempt(a, "3@x.test")).toBe(429);
    expect(warn).not.toHaveBeenCalled();
    answer = () => "-LOADING\r\n";
    expect(await attempt(a, "4@x.test")).not.toBe(429);
    expect(await attempt(a, "5@x.test")).not.toBe(429);
    expect(await attempt(a, "6@x.test")).toBe(429);
    expect(warn).toHaveBeenCalledWith("RateLimitStoreError", expect.any(Error));
  });
});
