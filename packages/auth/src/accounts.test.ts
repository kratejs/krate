import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryAdapter } from "./adapters/memory";
import { b64urlEncode } from "./bytes";
import { clearDiscoveryCache } from "./oauth-flow";
import { genericOAuth } from "./providers/oauth";
import { pqc } from "./pqc/index";
import { resetRateLimits } from "./ratelimit";
import { generateKemKey } from "./seal";
import { ORIGIN, SECRET, makeClient, testProviders, type Client } from "./test-utils";
import { resolveConfig } from "./config";
import { AuthError } from "./errors";
import type { AuthOptions } from "./types";

const PQC = pqc();
const FIELDS = ["access_token", "refresh_token", "id_token"] as const;

function jwt(claims: Record<string, unknown>): string {
  return [b64urlEncode(JSON.stringify({ alg: "RS256" })), b64urlEncode(JSON.stringify(claims)), "sig"].join(".");
}

let idToken: string | undefined;

function installIdp(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL) => {
      const url = new URL(String(input));
      if (url.pathname === "/token") {
        const response: Record<string, unknown> = { access_token: "at-1", token_type: "Bearer", expires_in: 3600, refresh_token: "rt-1", scope: "read:user" };
        if (idToken) response.id_token = idToken;
        return Response.json(response);
      }
      if (url.pathname === "/userinfo") return Response.json({ id: "gh-42", name: "Ada", email: "ada@example.com" });
      return new Response("not found", { status: 404 });
    }),
  );
}

function provider() {
  return genericOAuth({
    id: "idp",
    name: "Test IdP",
    clientId: "client-id",
    clientSecret: "client-secret",
    authorization: "https://idp.test/authorize",
    token: "https://idp.test/token",
    userinfo: "https://idp.test/userinfo",
    profile: (p) => ({ id: p.id, name: p.name, email: p.email }),
  });
}

async function signIn(c: Client): Promise<void> {
  const res = await c.post("/api/auth/signin/idp", { callbackUrl: "/dashboard" });
  const target = new URL(res.headers.get("location")!);
  const done = await c.request(`/api/auth/callback/idp?${new URLSearchParams({ code: "auth-code", state: target.searchParams.get("state") ?? "" })}`);
  expect(done.headers.get("location"), "callback redirect").toBe(`${ORIGIN}/dashboard`);
}

beforeEach(() => {
  resetRateLimits();
  clearDiscoveryCache();
  idToken = jwt({ iss: "https://idp.test", aud: "client-id", sub: "gh-42", exp: Math.floor(Date.now() / 1000) + 600 });
  installIdp();
});
afterEach(() => vi.unstubAllGlobals());

function setup(accounts?: AuthOptions["accounts"], extra: AuthOptions = {}) {
  const adapter = MemoryAdapter();
  const seen: Array<Record<string, unknown>> = [];
  const events: Array<Record<string, unknown>> = [];
  const c = makeClient({
    providers: [provider()],
    adapter,
    accounts,
    crypto: { providers: [...testProviders(), PQC] },
    callbacks: { signIn: ({ account }) => (seen.push({ ...account }), true) },
    events: { linkAccount: ({ account }) => void events.push({ ...account }) },
    ...extra,
  });
  return { adapter, c, seen, events, auth: c.auth };
}

const acct = (over: Record<string, unknown> = {}) => ({ provider: "idp", providerAccountId: "gh-42", ...over }) as Parameters<ReturnType<typeof setup>["auth"]["openAccountToken"]>[0];

const plainValues = () => ({ access_token: "at-1", refresh_token: "rt-1", id_token: expect.stringContaining(".") });

describe("accounts.sealTokens", () => {
  it("leaves tokens in plain text by default", async () => {
    const { adapter, c } = setup();
    await signIn(c);
    expect(adapter.store.accounts[0]).toMatchObject({ access_token: "at-1", refresh_token: "rt-1" });
    expect(adapter.store.accounts[0]!.id_token).toBe(idToken);
  });

  it("seals with the secret when true, and callbacks and events still see plain values", async () => {
    const { adapter, c, seen, events, auth } = setup({ sealTokens: true });
    await signIn(c);
    const row = adapter.store.accounts[0]!;
    for (const f of FIELDS) expect(row[f]).toMatch(/^k1\./);
    expect(row.expires_at).toBeTypeOf("number");
    expect(row.scope).toBe("read:user");
    expect(seen[0]).toMatchObject(plainValues());
    expect(events[0]).toMatchObject(plainValues());
    expect(await auth.openAccountToken(row, "access_token")).toBe("at-1");
    expect(await auth.openAccountToken(row, "refresh_token")).toBe("rt-1");
    expect(await auth.openAccountToken(row, "id_token")).toBe(idToken);
    expect(await auth.openAccountToken(null, "id_token")).toBeNull();
    expect(await auth.openAccountToken(undefined, "id_token")).toBeNull();
  });

  it("does not open a value copied to another account row", async () => {
    const { adapter, auth, c } = setup({ sealTokens: true });
    await signIn(c);
    const row = adapter.store.accounts[0]!;
    const otherAccount = { ...row, providerAccountId: "gh-43" };
    const otherProvider = { ...row, provider: "other" };
    for (const f of FIELDS) {
      expect(await auth.openAccountToken(otherAccount, f)).toBeNull();
      expect(await auth.openAccountToken(otherProvider, f)).toBeNull();
    }
    expect(await auth.openAccountToken(row, "access_token")).toBe("at-1");
  });

  it("keeps absent fields absent", async () => {
    idToken = undefined;
    const { adapter, c } = setup({ sealTokens: true });
    await signIn(c);
    expect(adapter.store.accounts[0]!.id_token).toBeNull();
  });

  it("does not open a value as another field", async () => {
    const { adapter, auth, c } = setup({ sealTokens: true });
    await signIn(c);
    const row = adapter.store.accounts[0]!;
    expect(await auth.openAccountToken({ ...row, refresh_token: row.access_token }, "refresh_token")).toBeNull();
    expect(await auth.openAccountToken(row, "access_token")).toBe("at-1");
  });

  it("passes unsealed legacy values through", async () => {
    const { auth } = setup({ sealTokens: true });
    expect(await auth.openAccountToken(acct({ access_token: "ya29.legacy-token" }), "access_token")).toBe("ya29.legacy-token");
    expect(await auth.openAccountToken(acct({ access_token: "" }), "access_token")).toBe("");
  });

  it("requireSealed returns null for unsealed values and still opens sealed ones", async () => {
    const { adapter, auth, c } = setup({ sealTokens: true, requireSealed: true });
    await signIn(c);
    expect(await auth.openAccountToken(adapter.store.accounts[0]!, "access_token")).toBe("at-1");
    expect(await auth.openAccountToken(acct({ access_token: "ya29.legacy-token" }), "access_token")).toBeNull();
    expect(await auth.openAccountToken(acct({ access_token: "" }), "access_token")).toBeNull();
  });

  it("returns null for a sealed value that fails to open", async () => {
    const { adapter, auth, c } = setup({ sealTokens: true });
    await signIn(c);
    const value = adapter.store.accounts[0]!.access_token!;
    expect(await auth.openAccountToken(acct({ access_token: `${value.slice(0, -4)}AAAA` }), "access_token")).toBeNull();
    expect(await auth.openAccountToken(acct({ access_token: "k1.garbage" }), "access_token")).toBeNull();
  });

  it("opens a value sealed under the previous secret", async () => {
    const adapter = MemoryAdapter();
    const old = "old-secret-with-plenty-of-entropy-0123456789";
    const first = makeClient({ providers: [provider()], adapter, secret: old, accounts: { sealTokens: true } });
    await signIn(first);
    const value = adapter.store.accounts[0]!.access_token!;
    const rotated = makeClient({ providers: [provider()], adapter, secret: [SECRET, old], accounts: { sealTokens: true } });
    expect(await rotated.auth.openAccountToken(acct({ access_token: value }), "access_token")).toBe("at-1");
    const dropped = makeClient({ providers: [provider()], adapter, secret: SECRET });
    expect(await dropped.auth.openAccountToken(acct({ access_token: value }), "access_token")).toBeNull();
  });

  it("seals an account linked to a signed-in user and to an existing email", async () => {
    const adapter = MemoryAdapter();
    const owner = await adapter.createUser({ email: "ada@example.com", emailVerified: null });
    const c = makeClient({ providers: [provider()], adapter, accounts: { sealTokens: true }, linking: { automatic: true } });
    await signIn(c);
    expect(adapter.store.accounts[0]).toMatchObject({ userId: owner.id });
    expect(adapter.store.accounts[0]!.access_token).toMatch(/^k1\./);
  });
});

describe("accounts.sealTokens with a public key", () => {
  it("stores kx1 values, opens with unsealKey and throws without it", async () => {
    const key = await generateKemKey("X-Wing", { crypto: [PQC] });
    const writer = setup({ sealTokens: { alg: key.alg, publicKey: key.publicKey } });
    await signIn(writer.c);
    const row = writer.adapter.store.accounts[0]!;
    for (const f of FIELDS) expect(row[f]).toMatch(/^kx1\.X-Wing\./);
    expect(writer.seen[0]).toMatchObject(plainValues());
    expect(writer.events[0]).toMatchObject(plainValues());

    const error = await writer.auth.openAccountToken(row, "access_token").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(AuthError);
    expect((error as AuthError).code).toBe("MissingUnsealKey");
    // symmetric and plain values still need no key
    expect(await writer.auth.openAccountToken(acct({ access_token: "plain" }), "access_token")).toBe("plain");

    const reader = setup({ requireSealed: true, unsealKey: { alg: key.alg, privateKey: key.privateKey } });
    expect(await reader.auth.openAccountToken(row, "access_token")).toBe("at-1");
    expect(await reader.auth.openAccountToken(row, "refresh_token")).toBe("rt-1");
    expect(await reader.auth.openAccountToken({ ...row, refresh_token: row.access_token }, "refresh_token")).toBeNull();
    expect(await reader.auth.openAccountToken({ ...row, providerAccountId: "gh-43" }, "access_token")).toBeNull();
    expect(await reader.auth.openAccountToken({ ...row, provider: "other" }, "access_token")).toBeNull();
    expect(await reader.auth.openAccountToken(acct({ access_token: "plain" }), "access_token")).toBeNull();
  });

  it("can read and write on one instance", async () => {
    const key = await generateKemKey("ML-KEM-768", { crypto: [PQC] });
    const both = setup({ sealTokens: { alg: key.alg, publicKey: key.publicKey }, unsealKey: { alg: key.alg, privateKey: key.privateKey } });
    await signIn(both.c);
    expect(await both.auth.openAccountToken(both.adapter.store.accounts[0]!, "refresh_token")).toBe("rt-1");
  });
});

describe("accounts validation", () => {
  const resolve = (accounts: AuthOptions["accounts"], providers = [PQC]) => resolveConfig({ secret: SECRET, accounts, crypto: { providers } }, {});

  it("names the import when the suite lacks the algorithm", async () => {
    const key = await generateKemKey("X-Wing", { crypto: [PQC] });
    let error: unknown;
    try {
      resolve({ sealTokens: { alg: "X-Wing", publicKey: key.publicKey } }, []);
    } catch (err) {
      error = err;
    }
    expect(error).toBeInstanceOf(AuthError);
    expect((error as AuthError).code).toBe("UnsupportedAlgorithm");
    expect((error as AuthError).message).toContain("@krate/auth/pqc");
    expect(() => resolve({ unsealKey: { alg: "X-Wing", privateKey: key.privateKey } }, [])).toThrow(/@krate\/auth\/pqc/);
  });

  it("rejects mismatched, malformed and unknown keys", async () => {
    const a = await generateKemKey("X-Wing", { crypto: [PQC] });
    const b = await generateKemKey("ML-KEM-768", { crypto: [PQC] });
    expect(() => resolve({ sealTokens: { alg: a.alg, publicKey: a.publicKey }, unsealKey: { alg: b.alg, privateKey: b.privateKey } })).toThrow(/same algorithm/);
    expect(() => resolve({ sealTokens: { alg: "X-Wing", publicKey: b.publicKey } })).toThrow(/public key must be 1216 bytes/);
    expect(() => resolve({ unsealKey: { alg: "X-Wing", privateKey: b.privateKey } })).toThrow(/private key must be 32 bytes/);
    expect(() => resolve({ sealTokens: { alg: "ML-KEM-512" as any, publicKey: "x" } })).toThrow(/unknown sealing algorithm/);
    expect(() => resolve({ sealTokens: "yes" as any })).toThrow(/sealTokens/);
    expect(() => resolve({ sealTokens: { alg: a.alg, publicKey: a.publicKey } })).not.toThrow();
    expect(() => resolve({ sealTokens: true })).not.toThrow();
  });
});
