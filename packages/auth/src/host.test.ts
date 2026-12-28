// The package under the Krate server, whose sidecar publishes the
// "krate.auth.host" object, and with a client that only pretends.
import { afterEach, beforeEach, describe, expect, it, test, vi } from "vitest";
import { MemoryAdapter } from "./adapters/memory";
import { b64urlDecode, b64urlEncode, utf8 } from "./bytes";
import { decodeToken, encodeToken, keyId, type TokenClaims } from "./crypto";
import { CLIENT_IP_HEADER, LIMITED_HEADER, SESSION_HEADER, type KrateHost } from "./host";
import { describeAuth } from "./native";
import { mlDsa, mlKem, pqc, xWing } from "./pqc/index";
import { credentials } from "./providers/credentials";
import { consume, resetRateLimits, type RateLimitStore } from "./ratelimit";
import { generateKemKey, openSealedString, sealTo } from "./seal";
import { ORIGIN, SECRET, makeAuth, makeClient, testSuite } from "./test-utils";

const HOST = Symbol.for("krate.auth.host");
const COOKIE = "krate-auth.session-token";
const setHost = (host?: KrateHost) => {
  if (host) (globalThis as any)[HOST] = host;
  else delete (globalThis as any)[HOST];
};

beforeEach(() => resetRateLimits());
afterEach(() => {
  setHost();
  vi.unstubAllEnvs();
});

const mint = (token: TokenClaims, secret = SECRET) => encodeToken({ token, secret, salt: COOKIE, maxAge: 3600 });
const request = (cookie: string, headers: Record<string, string> = {}, path = "/api/x") =>
  new Request(ORIGIN + path, { headers: { cookie: `${COOKIE}=${cookie}`, ...headers } });

describe("verified sessions", () => {
  const claims = { sub: "from-host", exp: Math.floor(Date.now() / 1000) + 60, iat: Math.floor(Date.now() / 1000) };
  const host = async (over: Partial<{ kid: string; claims: TokenClaims }> = {}) => {
    const kid = await keyId(testSuite, SECRET);
    return vi.fn((header: string, name: string, raw: string) => (header === "good" && name === COOKIE && raw.length > 0 ? { kid, claims, ...over } : null));
  };

  it("uses the claims the server verified", async () => {
    const openSession = await host();
    setHost({ openSession });
    const token = await mint({ sub: "from-cookie" });
    const session = await makeAuth().auth(request(token, { [SESSION_HEADER]: "good" }));
    expect(session?.user.id).toBe("from-host");
    expect(openSession).toHaveBeenCalledWith("good", COOKIE, token);
  });

  it("never reads the header without the server", async () => {
    const auth = makeAuth();
    expect((await auth.auth(request(await mint({ sub: "from-cookie" }), { [SESSION_HEADER]: "good" })))?.user.id).toBe("from-cookie");
    expect(await auth.auth(request("garbage", { [SESSION_HEADER]: "good" }))).toBeNull();
  });

  it("decodes the cookie when the header is not for it", async () => {
    const token = await mint({ sub: "from-cookie" });
    const auth = makeAuth();
    const id = async (headers: Record<string, string>) => (await auth.auth(request(token, headers)))?.user.id;
    setHost({ openSession: await host() });
    expect(await id({ [SESSION_HEADER]: "forged" })).toBe("from-cookie");
    expect(await id({})).toBe("from-cookie");
    // Another instance's secret, an ended or a future session.
    setHost({ openSession: await host({ kid: "other" }) });
    expect(await id({ [SESSION_HEADER]: "good" })).toBe("from-cookie");
    setHost({ openSession: await host({ claims: { ...claims, exp: 1 } }) });
    expect(await id({ [SESSION_HEADER]: "good" })).toBe("from-cookie");
    setHost({ openSession: await host({ claims: { ...claims, nbf: 4e9 } }) });
    expect(await id({ [SESSION_HEADER]: "good" })).toBe("from-cookie");
  });

  it("needs the cookie itself", async () => {
    setHost({ openSession: await host() });
    expect(await makeAuth().auth(new Request(ORIGIN, { headers: { [SESSION_HEADER]: "good" } }))).toBeNull();
  });

  it("leaves a custom decoder in charge", async () => {
    const openSession = await host();
    setHost({ openSession });
    const auth = makeAuth({ jwt: { decode: async () => ({ sub: "custom" }) } });
    expect((await auth.auth(request("x", { [SESSION_HEADER]: "good" })))?.user.id).toBe("custom");
    expect(openSession).not.toHaveBeenCalled();
  });
});

test("a token is rejected before its nbf", async () => {
  const token = await encodeToken({ token: { sub: "a", nbf: 2000 }, secret: SECRET, salt: "s", now: 1000_000 });
  const at = (now: number) => decodeToken({ token, secret: SECRET, salt: "s", now });
  expect(await at(1999_000)).toBeNull();
  expect((await at(2000_000))?.sub).toBe("a");
});

describe("describeAuth", () => {
  const provider = credentials({ authorize: async () => null });

  it("says what the server may enforce", () => {
    vi.stubEnv("AUTH_URL", "https://app.example.com/x");
    const d = describeAuth(makeAuth({ providers: [provider], protect: [{ source: "/a" }], rateLimit: { max: 3 }, twoFactor: { enabled: true } }).config());
    expect(d).toMatchObject({ enabled: true, tokens: true, admit: true, authorized: false, unavailable: null, origin: "https://app.example.com", secure: true, secrets: [SECRET], rateLimit: { max: 3, window: 60 } });
    expect(d.limits).toContainEqual({ method: "POST", path: "callback/credentials", action: "credentials", max: 3 });
    expect(d.limits).toContainEqual({ method: "POST", path: "2fa/verify", action: "2fa-verify", max: 3 });
  });

  it("claims nothing that JavaScript decides", () => {
    const of = (options: Parameters<typeof makeAuth>[0]) => describeAuth(makeAuth(options).config());
    expect(of({ adapter: MemoryAdapter() }).tokens).toBe(false);
    expect(of({ jwt: { decode: async () => null } }).tokens).toBe(false);
    expect(of({ crypto: { providers: [{ name: "kms", aead: () => testSuite.aead("A256GCM") }] } }).tokens).toBe(false);
    expect(of({ callbacks: { session: ({ session }) => session } }).admit).toBe(false);
    expect(of({ events: { session: () => {} } }).admit).toBe(false);
    expect(of({ callbacks: { authorized: () => true } }).authorized).toBe(true);
    expect(of({ rateLimit: { enabled: false } })).toMatchObject({ rateLimit: null, limits: [] });
  });

  it("reports a configuration no session can be read with", () => {
    expect(describeAuth(makeAuth({ secret: "" }).config()).unavailable).toBe("authentication is not configured");
    vi.stubEnv("NODE_ENV", "production");
    expect(describeAuth(makeAuth().config()).unavailable).toBe("authentication is not configured");
    vi.stubEnv("AUTH_URL", "not a url");
    expect(describeAuth(makeAuth().config()).unavailable).toBe("authentication unavailable");
  });

  it("answers a probe through a wrapper, and requests as before", async () => {
    const auth = makeAuth({ protect: [{ source: "/a" }] });
    for (const fn of [auth.middleware, auth.handlers.GET, auth.handlers.POST]) {
      const seen: any[] = [];
      expect(await fn({ [Symbol.for("krate.auth.probe")]: (d: unknown) => seen.push(d) } as any)).toBeUndefined();
      expect(seen).toMatchObject([{ version: 1, protect: [{ source: "/a" }] }]);
    }
    expect((await auth.middleware(new Request(`${ORIGIN}/a`)))?.status).toBe(302);
  });
});

describe("rate limits", () => {
  const provider = credentials({ authorize: async () => null });
  const post = (c: ReturnType<typeof makeClient>, email: string, headers = {}) => c.post("/api/auth/callback/credentials", { email, password: "x" }, { json: true, headers });

  it("counts in the server, and the address only once", async () => {
    const limit = vi.fn(async () => ({ allowed: true, retryAfter: 0 }));
    setHost({ limit });
    const c = makeClient({ providers: [provider] });
    await post(c, "A@x.test", { [CLIENT_IP_HEADER]: "192.0.2.7" });
    expect(limit.mock.calls).toEqual([["credentials:ip:192.0.2.7", 20, 60], ["credentials:id:a@x.test", 20, 60]]);
    limit.mockClear();
    await post(c, "a@x.test", { [LIMITED_HEADER]: "credentials" });
    expect(limit.mock.calls).toEqual([["credentials:id:a@x.test", 20, 60]]);
    limit.mockResolvedValue({ allowed: false, retryAfter: 7 });
    const res = await post(c, "a@x.test");
    expect(res.status).toBe(429);
    expect(await res.json()).toMatchObject({ error: "RateLimited", message: "too many attempts, retry in 7s" });
  });

  it("ignores the server's headers from a client", async () => {
    const c = makeClient({ providers: [provider], rateLimit: { max: 1 } });
    const headers = (i: number) => ({ [LIMITED_HEADER]: "credentials", [CLIENT_IP_HEADER]: `10.0.0.${i}` });
    expect((await post(c, "a@x.test", headers(1))).status).not.toBe(429);
    expect((await post(c, "b@x.test", headers(2))).status).toBe(429);
  });

  it("counts every attempt in a configured store", async () => {
    setHost({ limit: vi.fn(async () => { throw new Error("not used"); }) });
    const store = { consume: vi.fn<RateLimitStore["consume"]>((key, max, window) => consume(key, max, window)) };
    const c = makeClient({ providers: [provider], rateLimit: { max: 1, store } });
    const headers = { [LIMITED_HEADER]: "credentials" };
    expect((await post(c, "a@x.test", headers)).status).not.toBe(429);
    expect((await post(c, "b@x.test", headers)).status).toBe(429);
    expect(store.consume.mock.calls.map(([key]) => key)).toEqual(["credentials:ip:unknown", "credentials:id:a@x.test", "credentials:ip:unknown"]);
  });

  it("keeps limiting when the store or the server fails", async () => {
    const down = async () => { throw new Error("down"); };
    for (const [host, store] of [[{ limit: down }, undefined], [undefined, { consume: down }]] as const) {
      resetRateLimits();
      setHost(host);
      const warn = vi.fn();
      const c = makeClient({ providers: [provider], rateLimit: { max: 1, store }, logger: { warn } });
      expect((await post(c, "a@x.test")).status).not.toBe(429);
      expect((await post(c, "a@x.test")).status).toBe(429);
      expect(warn).toHaveBeenCalledWith("RateLimitStoreError", expect.any(Error));
    }
  });
});

describe("native post-quantum operations", () => {
  const b64 = b64urlEncode;
  const failing = () => vi.fn(async () => { throw new Error("the Krate server answered 500"); });

  it("sends operations to the server", async () => {
    const js = pqc();
    const key = await js.signature!("ML-DSA-44")!.generateKey!();
    const message = utf8("m");
    const real = await js.signature!("ML-DSA-44")!.sign!(key.privateKey, message);
    const run = vi.fn(async (r: Record<string, unknown>) => (r.op === "sign" ? { signature: b64(real) } : { valid: false }));
    setHost({ crypto: run });
    const s = mlDsa().signature!("ML-DSA-44")!;
    expect(await s.sign!(key.privateKey, message)).toEqual(real);
    expect(run).toHaveBeenLastCalledWith({ op: "sign", alg: "ML-DSA-44", privateKey: b64(key.privateKey), message: b64(message) });
    // The server's "no" is an answer, not a failure to retry in JavaScript.
    expect(await s.verify(key.publicKey, message, real)).toBe(false);
  });

  it("falls back to JavaScript for an error or a malformed reply", async () => {
    for (const run of [failing(), vi.fn(async () => ({})), vi.fn(async () => ({ signature: "AAAA", valid: "yes", sharedSecret: "AA", ciphertext: "AA" }))]) {
      setHost({ crypto: run });
      const s = mlDsa().signature!("ML-DSA-44")!;
      const key = await s.generateKey!();
      const message = utf8("m");
      expect(await s.verify(key.publicKey, message, await s.sign!(key.privateKey, message))).toBe(true);
      for (const kem of [mlKem().kem!("ML-KEM-768")!, xWing().kem!("X-Wing")!]) {
        const k = await kem.generateKey();
        const { sharedSecret, ciphertext } = await kem.encapsulate(k.publicKey);
        expect(await kem.decapsulate(k.privateKey, ciphertext)).toEqual(sharedSecret);
      }
      expect(run).toHaveBeenCalledTimes(6);
    }
  });

  it("seals and opens in one step, or in JavaScript", async () => {
    const crypto = [pqc()];
    const key = await generateKemKey("X-Wing", { crypto });
    const sealed = await sealTo(key, "hello", { crypto, context: "c" });
    const run = vi.fn(async (r: Record<string, unknown>): Promise<Record<string, unknown>> => (r.op === "seal" ? { sealed } : { plaintext: r.context === "c" ? b64("hello") : null }));
    setHost({ crypto: run });
    expect(await sealTo(key, "hello", { crypto, context: "c" })).toBe(sealed);
    expect(b64urlDecode(run.mock.calls[0]![0].plaintext as string)).toEqual(utf8("hello"));
    expect(await openSealedString(key, sealed, { crypto, context: "c" })).toBe("hello");
    expect(await openSealedString(key, sealed, { crypto, context: "d" })).toBeNull();
    expect(run).toHaveBeenCalledTimes(3);
    setHost({ crypto: failing() });
    expect(await openSealedString(key, await sealTo(key, "again", { crypto }), { crypto })).toBe("again");
  });
});
