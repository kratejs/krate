import { AsyncLocalStorage } from "node:async_hooks";
import {
  createHash,
  createHmac,
  createPrivateKey,
  createPublicKey,
  generateKeyPairSync,
  sign as nodeSign,
  verify as nodeVerify,
  type KeyObject,
} from "node:crypto";
import { afterEach, describe, expect, it, vi } from "vitest";
import { defineAuth, generateSigningKey, AuthError, type AuthInstance } from "./index";
import { createTokenVerifier, jwkThumbprint } from "./tokens/index";
import { checkClaims } from "./tokens/verify";
import { resolveConfig } from "./config";
import type { JsonWebKeyLike, TokenAlg, TokenOptions } from "./tokens/types";
import { node } from "./crypto/node";
import { webcrypto } from "./crypto/webcrypto";
import type { CryptoProvider, ExternalSigner } from "./crypto/types";
import { mlDsa, pqc } from "./pqc/index";
import { credentials } from "./providers/credentials";
import { Client, ORIGIN, SECRET, makeAuth, testProviders } from "./test-utils";

const actionStore = new AsyncLocalStorage<any>();
(globalThis as any)[Symbol.for("krate.action.store")] = actionStore;

const ALGS: TokenAlg[] = ["EdDSA", "ES256", "ML-DSA-44", "ML-DSA-65", "ML-DSA-87"];
const PQ_ALGS = ALGS.filter((a) => a.startsWith("ML-DSA"));
const NODE = node();
const WEB = webcrypto();
const PQC = pqc();

const sets: Record<string, CryptoProvider[]> = { pure: [PQC], node: [NODE, PQC], webcrypto: [WEB, PQC] };
const nativeOf = (name: string, alg: TokenAlg) => (name === "node" ? NODE : name === "webcrypto" ? WEB : undefined)?.signature?.(alg) !== undefined;
const supportedBy = (name: string, alg: TokenAlg) => name === "pure" || nativeOf(name, alg);

const b64u = (value: string | Uint8Array) => Buffer.from(value).toString("base64url");
const decodeJson = (part: string) => JSON.parse(Buffer.from(part, "base64url").toString("utf8"));
const now = () => Math.floor(Date.now() / 1000);

function tokens(keys: TokenOptions["keys"], extra: TokenOptions = {}, providers: CryptoProvider[] = [...testProviders(), PQC]): AuthInstance {
  return makeAuth({ tokens: { keys, ...extra }, crypto: { providers } });
}

async function key(alg: TokenAlg, kid?: string) {
  return generateSigningKey(alg, { crypto: [...testProviders(), PQC], kid });
}

function secretOf(jwk: JsonWebKeyLike): string {
  return (jwk.d ?? jwk.priv) as string;
}

/** Signs with node:crypto, independent of the code under test. */
function forge(priv: JsonWebKeyLike, header: Record<string, unknown>, payload: unknown, alg: "EdDSA" | "ES256" = priv.kty === "OKP" ? "EdDSA" : "ES256"): string {
  const input = `${b64u(JSON.stringify(header))}.${b64u(typeof payload === "string" ? payload : JSON.stringify(payload))}`;
  const keyObject = createPrivateKey({ key: priv as any, format: "jwk" });
  const sig = alg === "EdDSA" ? nodeSign(null, Buffer.from(input), keyObject) : nodeSign("sha256", Buffer.from(input), { key: keyObject, dsaEncoding: "ieee-p1363" });
  return `${input}.${b64u(sig)}`;
}

function claims(over: Record<string, unknown> = {}) {
  const t = now();
  return { sub: "u1", iat: t, nbf: t, exp: t + 300, ...over };
}

function headerOf(priv: JsonWebKeyLike) {
  return { alg: priv.kty === "OKP" ? "EdDSA" : "ES256", kid: priv.kid, typ: "JWT" };
}

afterEach(() => {
  vi.unstubAllEnvs();
  vi.useRealTimers();
});

describe.each(ALGS)("%s round trip", (alg) => {
  for (const name of Object.keys(sets)) {
    describe.skipIf(!supportedBy(name, alg))(`on ${name}`, () => {
      it("issues and verifies", async () => {
        const k = await generateSigningKey(alg, { crypto: sets[name] });
        const auth = tokens([k.privateJwk], { issuer: "https://issuer.test", audience: "api" }, sets[name]);
        const token = await auth.issueToken({ subject: "user-1", claims: { role: "admin" } });
        const header = decodeJson(token.split(".")[0]!);
        expect(header).toEqual({ alg, kid: k.publicJwk.kid, typ: "JWT" });
        const verified = await auth.verifyToken(token);
        expect(verified).toMatchObject({ iss: "https://issuer.test", sub: "user-1", aud: "api", role: "admin" });
        expect(verified!.exp! - verified!.iat!).toBe(300);
        expect(verified!.nbf).toBe(verified!.iat);
        expect(typeof verified!.jti).toBe("string");
      });
    });
  }

  it("verifies across providers", async () => {
    const k = await key(alg);
    const names = Object.keys(sets).filter((n) => supportedBy(n, alg));
    for (const signer of names) {
      const issuer = tokens([k.privateJwk], {}, sets[signer]);
      const token = await issuer.issueToken({ subject: "x" });
      for (const verifier of names) {
        expect(await tokens([k.privateJwk], {}, sets[verifier]).verifyToken(token), `${signer} -> ${verifier}`).toMatchObject({ sub: "x" });
      }
    }
  });
});

describe("interop with node:crypto", () => {
  it.each(["EdDSA", "ES256"] as const)("verifies an issued %s token with crypto.verify", async (alg) => {
    const k = await key(alg);
    const token = await tokens([k.privateJwk]).issueToken({ subject: "u" });
    const [h, p, s] = token.split(".") as [string, string, string];
    const pub = createPublicKey({ key: k.publicJwk as any, format: "jwk" });
    const data = Buffer.from(`${h}.${p}`);
    const sig = Buffer.from(s, "base64url");
    const ok = alg === "EdDSA" ? nodeVerify(null, data, pub, sig) : nodeVerify("sha256", data, { key: pub, dsaEncoding: "ieee-p1363" }, sig);
    expect(ok).toBe(true);
    expect(sig).toHaveLength(64);
  });

  const nativeAkp = (() => {
    try {
      const probe = generateKeyPairSync("ml-dsa-65" as any);
      return probe.publicKey.export({ format: "jwk" }).kty === "AKP";
    } catch {
      return false;
    }
  })();

  it.skipIf(!nativeAkp).each(PQ_ALGS)("verifies an issued %s token via a published AKP JWK", async (alg) => {
    const k = await key(alg);
    const token = await tokens([k.privateJwk]).issueToken({ subject: "u" });
    const [h, p, s] = token.split(".") as [string, string, string];
    const pub = createPublicKey({ key: { kty: "AKP", alg, pub: k.publicJwk.pub } as any, format: "jwk" });
    expect(nodeVerify(null, Buffer.from(`${h}.${p}`), pub, Buffer.from(s, "base64url"))).toBe(true);
  });

  it.skipIf(!nativeAkp)("accepts a native ML-DSA signature", async () => {
    const pair = generateKeyPairSync("ml-dsa-65" as any);
    const jwk = pair.publicKey.export({ format: "jwk" }) as JsonWebKeyLike;
    const header = { alg: "ML-DSA-65", kid: "n1", typ: "JWT" };
    const input = `${b64u(JSON.stringify(header))}.${b64u(JSON.stringify(claims()))}`;
    const token = `${input}.${b64u(nodeSign(null, Buffer.from(input), pair.privateKey))}`;
    const verify = createTokenVerifier({ jwks: { keys: [{ ...jwk, kid: "n1" }] }, algorithms: ["ML-DSA-65"], crypto: [PQC] });
    expect(await verify(token)).toMatchObject({ sub: "u1" });
  });
});

describe("RFC 7638 thumbprints", () => {
  it("matches the RFC example", async () => {
    const jwk = {
      kty: "RSA",
      n: "0vx7agoebGcQSuuPiLJXZptN9nndrQmbXEps2aiAFbWhM78LhWx4cbbfAAtVT86zwu1RK7aPFFxuhDR1L6tSoc_BJECPebWKRXjBZCiFV4n3oknjhMstn64tZ_2W-5JsGY4Hc5n9yBXArwl93lqt7_RN5w6Cf0h4QyQ5v-65YGjQR0_FDW2QvzqY368QQMicAtaSqzs8KJZgnYb9c7d0zgdAZHzu6qMQvRL5hajrn1n91CbOpbISD08qNLyrdkt-bFTWhAI4vMQFh6WeZu0fM4lFd2NcRwr3XPksINHaQ-G_xBniIqbw0Ls1jF44-csFCur-kEgU8awapJzKnqDKgw",
      e: "AQAB",
      alg: "RS256",
      kid: "2011-04-29",
    };
    expect(await jwkThumbprint(jwk)).toBe("NzbLsXh8uDCcd-6MNwXF4W_7noWXFZAfHkxZsRGC9Xs");
  });

  it("matches node:crypto for OKP and EC keys", async () => {
    const ed = generateKeyPairSync("ed25519").publicKey.export({ format: "jwk" }) as { x: string };
    expect(await jwkThumbprint({ kty: "OKP", crv: "Ed25519", x: ed.x })).toBe(createHash("sha256").update(`{"crv":"Ed25519","kty":"OKP","x":"${ed.x}"}`).digest("base64url"));
    const ec = generateKeyPairSync("ec", { namedCurve: "P-256" }).publicKey.export({ format: "jwk" }) as { x: string; y: string };
    expect(await jwkThumbprint({ ...ec, kid: "ignored", alg: "ES256" })).toBe(createHash("sha256").update(`{"crv":"P-256","kty":"EC","x":"${ec.x}","y":"${ec.y}"}`).digest("base64url"));
  });

  it("uses alg, kty, pub for AKP and is the default kid", async () => {
    const k = await key("ML-DSA-44");
    const expected = createHash("sha256").update(`{"alg":"ML-DSA-44","kty":"AKP","pub":"${k.publicJwk.pub}"}`).digest("base64url");
    expect(await jwkThumbprint(k.publicJwk, { crypto: [PQC] })).toBe(expected);
    expect(k.publicJwk.kid).toBe(expected);
    expect(k.privateJwk.kid).toBe(expected);
  });

  it("rejects keys it cannot canonicalize", async () => {
    await expect(jwkThumbprint({ kty: "oct", k: "AA" })).rejects.toMatchObject({ code: "InvalidJwk" });
    await expect(jwkThumbprint({ kty: "OKP", crv: "Ed25519" })).rejects.toMatchObject({ code: "InvalidJwk" });
  });
});

describe("generateSigningKey", () => {
  it("builds strict JWKs", async () => {
    const ed = await generateSigningKey("EdDSA");
    expect(Object.keys(ed.publicJwk).sort()).toEqual(["alg", "crv", "kid", "kty", "use", "x"]);
    expect(Object.keys(ed.privateJwk).sort()).toEqual(["alg", "crv", "d", "kid", "kty", "use", "x"]);
    const ec = await generateSigningKey("ES256", { kid: "mine" });
    expect(ec.publicJwk).toMatchObject({ kty: "EC", crv: "P-256", kid: "mine", alg: "ES256", use: "sig" });
    const pq = await generateSigningKey("ML-DSA-65", { crypto: [PQC] });
    expect(pq.privateJwk).toMatchObject({ kty: "AKP", alg: "ML-DSA-65" });
    expect(Buffer.from(pq.privateJwk.priv as string, "base64url")).toHaveLength(32);
    expect(Buffer.from(pq.publicJwk.pub as string, "base64url")).toHaveLength(1952);
    expect(pq.publicJwk).not.toHaveProperty("priv");
  });

  it("names the provider import when ML-DSA is unavailable", async () => {
    await expect(generateSigningKey("ML-DSA-65")).rejects.toThrow(/@krate\/auth\/pqc/);
    await expect(generateSigningKey("HS256" as any)).rejects.toMatchObject({ code: "Configuration" });
  });
});

describe("rejections", () => {
  async function setup() {
    const ed = await key("EdDSA");
    const ec = await key("ES256");
    const auth = tokens([ed.privateJwk, ec.privateJwk], { issuer: "https://issuer.test", audience: "api" });
    return { ed, ec, auth };
  }

  it("accepts a well formed forged token (the forge helper is sound)", async () => {
    const { ed, ec, auth } = await setup();
    for (const k of [ed, ec]) {
      const token = forge(k.privateJwk, headerOf(k.privateJwk), claims({ iss: "https://issuer.test", aud: ["x", "api"] }));
      expect(await auth.verifyToken(token)).toMatchObject({ sub: "u1" });
    }
  });

  it("rejects a tampered payload and a tampered signature", async () => {
    const { auth } = await setup();
    const token = await auth.issueToken({ subject: "u" });
    const [h, p, s] = token.split(".") as [string, string, string];
    const payload = decodeJson(p);
    expect(await auth.verifyToken(`${h}.${b64u(JSON.stringify({ ...payload, sub: "admin" }))}.${s}`)).toBeNull();
    const bytes = Buffer.from(s, "base64url");
    bytes[0] ^= 1;
    expect(await auth.verifyToken(`${h}.${p}.${b64u(bytes)}`)).toBeNull();
    expect(await auth.verifyToken(token)).not.toBeNull();
  });

  it("rejects a wrong or missing kid match", async () => {
    const { ed, auth } = await setup();
    const good = { iss: "https://issuer.test", aud: "api" };
    expect(await auth.verifyToken(forge(ed.privateJwk, { ...headerOf(ed.privateJwk), kid: "other" }, claims(good)))).toBeNull();
    const { kid: _kid, ...noKid } = headerOf(ed.privateJwk);
    expect(await auth.verifyToken(forge(ed.privateJwk, noKid, claims(good)))).toMatchObject({ sub: "u1" });
  });

  it("rejects an alg swapped to another allowed algorithm, even with a valid signature", async () => {
    const { ed, ec, auth } = await setup();
    const good = { iss: "https://issuer.test", aud: "api" };
    // The EdDSA key signs a header that claims ES256 and names the EdDSA key.
    expect(await auth.verifyToken(forge(ed.privateJwk, { alg: "ES256", kid: ed.publicJwk.kid }, claims(good), "EdDSA"))).toBeNull();
    expect(await auth.verifyToken(forge(ec.privateJwk, { alg: "EdDSA", kid: ec.publicJwk.kid }, claims(good), "ES256"))).toBeNull();
  });

  it("without a kid only tries keys of the header algorithm", async () => {
    const { ed, ec, auth } = await setup();
    const good = { iss: "https://issuer.test", aud: "api" };
    expect(await auth.verifyToken(forge(ec.privateJwk, { alg: "ES256" }, claims(good)))).not.toBeNull();
    // An EdDSA signature under a header that says ES256 does not verify with the ES256 key.
    expect(await auth.verifyToken(forge(ed.privateJwk, { alg: "ES256" }, claims(good), "EdDSA"))).toBeNull();
  });

  it("rejects alg none, HS256 and unknown algorithms", async () => {
    const { ed, auth } = await setup();
    const payload = claims({ iss: "https://issuer.test", aud: "api" });
    const body = b64u(JSON.stringify(payload));
    expect(await auth.verifyToken(`${b64u(JSON.stringify({ alg: "none", kid: ed.publicJwk.kid }))}.${body}.`)).toBeNull();
    expect(await auth.verifyToken(`${b64u(JSON.stringify({ alg: "none" }))}.${body}.${b64u(Buffer.alloc(64))}`)).toBeNull();
    const input = `${b64u(JSON.stringify({ alg: "HS256", kid: ed.publicJwk.kid }))}.${body}`;
    const mac = createHmac("sha256", Buffer.from(ed.publicJwk.x as string, "base64url")).update(input).digest();
    expect(await auth.verifyToken(`${input}.${b64u(mac)}`)).toBeNull();
    expect(await auth.verifyToken(`${b64u(JSON.stringify({ alg: "RS256" }))}.${body}.${b64u(Buffer.alloc(256))}`)).toBeNull();
    expect(await auth.verifyToken(`${b64u(JSON.stringify({ alg: 5 }))}.${body}.${b64u(Buffer.alloc(64))}`)).toBeNull();
  });

  it("rejects any crit header", async () => {
    const { ed, auth } = await setup();
    const good = { iss: "https://issuer.test", aud: "api" };
    expect(await auth.verifyToken(forge(ed.privateJwk, { ...headerOf(ed.privateJwk), crit: ["exp"] }, claims(good)))).toBeNull();
    expect(await auth.verifyToken(forge(ed.privateJwk, { ...headerOf(ed.privateJwk), crit: [] }, claims(good)))).toBeNull();
  });

  it("enforces exp, nbf and iat with the clock tolerance", async () => {
    const { ed, auth } = await setup();
    const t = now();
    const run = (over: Record<string, unknown>) => auth.verifyToken(forge(ed.privateJwk, headerOf(ed.privateJwk), claims({ iss: "https://issuer.test", aud: "api", ...over })));
    expect(await run({})).not.toBeNull();
    expect(await run({ exp: t - 60 })).toBeNull();
    expect(await run({ exp: t - 2 })).not.toBeNull();
    expect(await run({ nbf: t + 60 })).toBeNull();
    expect(await run({ nbf: t + 2 })).not.toBeNull();
    expect(await run({ iat: t + 60 })).toBeNull();
    expect(await run({ exp: undefined })).toBeNull();
    expect(await run({ exp: "9999999999" })).toBeNull();
    expect(await run({ nbf: "0" })).toBeNull();
  });

  it("treats a real token as expired once its lifetime passed", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const { auth } = await setup();
    const token = await auth.issueToken({ subject: "u", maxAge: 60 });
    expect(await auth.verifyToken(token)).not.toBeNull();
    vi.setSystemTime(Date.now() + 66_000);
    expect(await auth.verifyToken(token)).toBeNull();
  });

  it("checks issuer and audience", async () => {
    const { ed, auth } = await setup();
    const header = headerOf(ed.privateJwk);
    expect(await auth.verifyToken(forge(ed.privateJwk, header, claims({ iss: "https://evil.test", aud: "api" })))).toBeNull();
    expect(await auth.verifyToken(forge(ed.privateJwk, header, claims({ aud: "api" })))).toBeNull();
    expect(await auth.verifyToken(forge(ed.privateJwk, header, claims({ iss: "https://issuer.test", aud: "other" })))).toBeNull();
    expect(await auth.verifyToken(forge(ed.privateJwk, header, claims({ iss: "https://issuer.test" })))).toBeNull();
    expect(await auth.verifyToken(forge(ed.privateJwk, header, claims({ iss: "https://issuer.test", aud: ["a", "api"] })))).not.toBeNull();
    const t = await auth.issueToken({ subject: "u", audience: "billing" });
    expect(await auth.verifyToken(t)).toBeNull();
    expect(await auth.verifyToken(t, { audience: "billing" })).not.toBeNull();
    expect(await auth.verifyToken(t, { audience: ["x", "billing"] })).not.toBeNull();
    const other = tokens([ed.privateJwk, (await setup()).ec.privateJwk], { issuer: "https://other.test", audience: "api" });
    expect(await other.verifyToken(await auth.issueToken({ subject: "u", audience: "api" }))).toBeNull();
  });

  it("rejects oversized and malformed input before parsing", async () => {
    const { auth } = await setup();
    const big = await auth.issueToken({ subject: "u", audience: "api", claims: { pad: "x".repeat(20000) } });
    expect(big.length).toBeGreaterThan(16384);
    expect(await auth.verifyToken(big)).toBeNull();
    const ok = await auth.issueToken({ subject: "u", audience: "api" });
    for (const bad of ["", "a.b", `${ok}.x`, ok.replace(/\./, "!"), ok + "=", `a.${ok.split(".")[1]}.`, null, 5, undefined, {}]) {
      expect(await auth.verifyToken(bad as any)).toBeNull();
    }
  });

  it("rejects a signature of the wrong length for the algorithm", async () => {
    const { ed, auth } = await setup();
    const t = forge(ed.privateJwk, headerOf(ed.privateJwk), claims({ iss: "https://issuer.test", aud: "api" }));
    const [h, p] = t.split(".");
    expect(await auth.verifyToken(`${h}.${p}.${b64u(Buffer.alloc(63))}`)).toBeNull();
    expect(await auth.verifyToken(`${h}.${p}.${b64u(Buffer.alloc(65))}`)).toBeNull();
  });

  it("refuses to override registered claims in issueToken", async () => {
    const { auth } = await setup();
    for (const name of ["iss", "sub", "aud", "iat", "nbf", "exp", "jti"]) {
      await expect(auth.issueToken({ subject: "u", claims: { [name]: "x" } }), name).rejects.toMatchObject({ code: "InvalidClaims" });
    }
    const t = await auth.issueToken({ subject: "u", audience: "api", claims: { scope: "read", nested: { a: 1 } } });
    expect(decodeJson(t.split(".")[1]!)).toMatchObject({ scope: "read", nested: { a: 1 } });
    await expect(auth.issueToken({ subject: "u", maxAge: 0 })).rejects.toBeInstanceOf(AuthError);
  });

  it("gives every token a distinct jti", async () => {
    const { auth } = await setup();
    const a = decodeJson((await auth.issueToken({ subject: "u" })).split(".")[1]!);
    const b = decodeJson((await auth.issueToken({ subject: "u" })).split(".")[1]!);
    expect(a.jti).not.toBe(b.jti);
  });
});

describe("key ring", () => {
  it("signs with the first key and still verifies the others (rotation)", async () => {
    const k1 = await key("EdDSA");
    const k2 = await key("ES256");
    const before = await tokens([k1.privateJwk]).issueToken({ subject: "u" });
    const rotated = tokens([k2.privateJwk, k1.privateJwk]);
    const after = await rotated.issueToken({ subject: "u" });
    expect(decodeJson(after.split(".")[0]!).kid).toBe(k2.publicJwk.kid);
    expect(await rotated.verifyToken(before)).toMatchObject({ sub: "u" });
    expect(await rotated.verifyToken(after)).toMatchObject({ sub: "u" });
    const removed = tokens([k2.privateJwk]);
    expect(await removed.verifyToken(before)).toBeNull();
    expect((await rotated.jwks()).keys.map((k) => k.kid)).toEqual([k2.publicJwk.kid, k1.publicJwk.kid]);
  });

  it("accepts public-only entries after the signing key", async () => {
    const k1 = await key("EdDSA");
    const old = await key("ES256");
    const oldToken = await tokens([old.privateJwk]).issueToken({ subject: "u" });
    const auth = tokens([k1.privateJwk, old.publicJwk]);
    expect(await auth.verifyToken(oldToken)).toMatchObject({ sub: "u" });
    expect(decodeJson((await auth.issueToken({ subject: "u" })).split(".")[0]!).kid).toBe(k1.publicJwk.kid);
  });

  it("rejects a public-only first entry", async () => {
    const k = await key("EdDSA");
    const auth = tokens([k.publicJwk]);
    await expect(auth.issueToken({ subject: "u" })).rejects.toMatchObject({ code: "InvalidSigningKey", message: expect.stringContaining("first entry") });
  });

  it("rejects duplicate kids", async () => {
    const a = await key("EdDSA", "same");
    const b = await key("ES256", "same");
    await expect(tokens([a.privateJwk, b.publicJwk]).jwks()).rejects.toMatchObject({ code: "InvalidSigningKey", message: expect.stringContaining("duplicate kid") });
  });

  it.each(ALGS)("rejects a mismatched %s private and public part without echoing the key", async (alg) => {
    const a = await key(alg);
    const b = await key(alg);
    const member = alg.startsWith("ML-DSA") ? "pub" : "x";
    const bad = { ...a.privateJwk, [member]: b.publicJwk[member] } as JsonWebKeyLike;
    if (alg === "ES256") bad.y = b.publicJwk.y;
    const err = await tokens([bad]).issueToken({ subject: "u" }).catch((e) => e);
    expect(err).toBeInstanceOf(AuthError);
    expect(err.code).toBe("InvalidSigningKey");
    expect(err.message).toMatch(/do not match/);
    expect(err.message).not.toContain(secretOf(a.privateJwk));
    expect(JSON.stringify(err)).not.toContain(secretOf(a.privateJwk));
  });

  it("rejects a private part of the wrong length", async () => {
    for (const alg of ALGS) {
      const k = await key(alg);
      const name = alg.startsWith("ML-DSA") ? "priv" : "d";
      const short = { ...k.privateJwk, [name]: b64u(Buffer.alloc(31, 7)) };
      const err = await tokens([short]).issueToken({ subject: "u" }).catch((e) => e);
      expect(err.code, alg).toBe("InvalidSigningKey");
      expect(err.message).toMatch(/32 bytes/);
    }
  });

  it("validates members strictly", async () => {
    const k = await key("EdDSA");
    const ec = await key("ES256");
    const pq = await key("ML-DSA-65");
    const cases: Array<[string, JsonWebKeyLike, RegExp]> = [
      ["bad base64url", { ...k.privateJwk, x: "not base64!" }, /base64url/],
      ["short x", { ...k.privateJwk, x: b64u(Buffer.alloc(31)) }, /32 bytes/],
      ["wrong curve", { ...k.privateJwk, crv: "Ed448" }, /Ed25519/],
      ["wrong ec curve", { ...ec.privateJwk, crv: "P-384" }, /P-256/],
      ["alg mismatch", { ...k.privateJwk, alg: "ES256" }, /does not match/],
      ["use enc", { ...k.privateJwk, use: "enc" }, /use/],
      ["akp without alg", (({ alg: _a, ...rest }) => rest)(pq.privateJwk) as JsonWebKeyLike, /alg/],
      ["akp wrong pub length", { ...pq.privateJwk, pub: b64u(Buffer.alloc(1312)) }, /1952 bytes/],
      ["akp unknown alg", { ...pq.privateJwk, alg: "ML-DSA-99" }, /unsupported AKP/],
      ["oct", { kty: "oct", k: "AAAA" }, /unsupported key type/],
      ["rsa", { kty: "RSA", n: "AQAB", e: "AQAB" }, /verify-only/],
      ["not an object", "nope" as any, /JSON object/],
    ];
    for (const [name, jwk, message] of cases) {
      const err = await tokens([jwk]).jwks().catch((e) => e);
      expect(err?.code, name).toBe("InvalidSigningKey");
      expect(err.message, name).toMatch(message);
    }
  });

  it("names the provider import when a PQ key has no PQ provider", async () => {
    const k = await generateSigningKey("ML-DSA-65", { crypto: [PQC] });
    const auth = defineAuth({ secret: SECRET, crypto: { providers: [] }, tokens: { keys: [k.privateJwk] } });
    const err = await auth.issueToken({ subject: "u" }).catch((e) => e);
    expect(err.code).toBe("InvalidSigningKey");
    expect(err.message).toContain("@krate/auth/pqc");
    expect(err.message).not.toContain(secretOf(k.privateJwk));
  });

  it("fails every entry point with MissingSigningKey when nothing is configured", async () => {
    const auth = makeAuth();
    for (const run of [() => auth.issueToken({ subject: "u" }), () => auth.verifyToken("a.b.c"), () => auth.jwks()]) {
      const err = await run().catch((e: any) => e);
      expect(err).toBeInstanceOf(AuthError);
      expect(err.code).toBe("MissingSigningKey");
      expect(err.status).toBe(500);
      expect(err.message).toContain("generateSigningKey");
      expect(err.message).toContain("AUTH_SIGNING_KEYS");
    }
    expect(await tokens([]).jwks().catch((e) => e.code)).toBe("MissingSigningKey");
  });

  it("reads AUTH_SIGNING_KEYS as a JWK Set or a bare array", async () => {
    const k = await key("ES256");
    vi.stubEnv("AUTH_SIGNING_KEYS", JSON.stringify({ keys: [k.privateJwk] }));
    const a = makeAuth();
    expect(await a.verifyToken(await a.issueToken({ subject: "u" }))).toMatchObject({ sub: "u" });
    vi.stubEnv("AUTH_SIGNING_KEYS", JSON.stringify([k.privateJwk]));
    const b = makeAuth();
    expect(await b.verifyToken(await a.issueToken({ subject: "u" }))).toMatchObject({ sub: "u" });
    vi.stubEnv("AUTH_SIGNING_KEYS", "{not json");
    const err = await makeAuth().issueToken({ subject: "u" }).catch((e) => e);
    expect(err.code).toBe("InvalidSigningKey");
    expect(err.message).not.toContain("not json");
    vi.stubEnv("AUTH_SIGNING_KEYS", JSON.stringify({ nope: 1 }));
    expect((await makeAuth().jwks().catch((e) => e)).code).toBe("InvalidSigningKey");
  });

  it("accepts the same JSON as a string option", async () => {
    const k = await key("EdDSA");
    const auth = tokens(JSON.stringify({ keys: [k.privateJwk] }));
    expect(await auth.verifyToken(await auth.issueToken({ subject: "u" }))).not.toBeNull();
  });

  it("takes the issuer from AUTH_URL", async () => {
    vi.stubEnv("AUTH_URL", "https://auth.example.com/some/path");
    const k = await key("EdDSA");
    const auth = tokens([k.privateJwk]);
    const t = await auth.issueToken({ subject: "u" });
    expect(decodeJson(t.split(".")[1]!).iss).toBe("https://auth.example.com");
    expect(await auth.verifyToken(t)).not.toBeNull();
    expect(decodeJson((await tokens([k.privateJwk], { issuer: "x" }).issueToken({ subject: "u" })).split(".")[1]!).iss).toBe("x");
  });

  it("omits iss and aud when they are not known", async () => {
    const k = await key("EdDSA");
    const p = decodeJson((await tokens([k.privateJwk]).issueToken({ subject: "u" })).split(".")[1]!);
    expect(p).not.toHaveProperty("iss");
    expect(p).not.toHaveProperty("aud");
  });
});

describe("ExternalSigner", () => {
  const rawEc = (pub: KeyObject) => {
    const j = pub.export({ format: "jwk" }) as { x: string; y: string };
    return Buffer.concat([Buffer.from([4]), Buffer.from(j.x, "base64url"), Buffer.from(j.y, "base64url")]);
  };

  function es256Signer(encoding: "ieee-p1363" | "der" = "ieee-p1363", kid?: string): ExternalSigner & { calls: number } {
    const pair = generateKeyPairSync("ec", { namedCurve: "P-256" });
    const signer = {
      alg: "ES256" as const,
      kid,
      publicKey: new Uint8Array(rawEc(pair.publicKey)),
      calls: 0,
      async sign(message: Uint8Array) {
        signer.calls++;
        return new Uint8Array(nodeSign("sha256", message, { key: pair.privateKey, dsaEncoding: encoding }));
      },
    };
    return signer;
  }

  it("signs ES256 and defaults the kid to the thumbprint", async () => {
    const signer = es256Signer();
    const auth = tokens([signer]);
    const token = await auth.issueToken({ subject: "u" });
    expect(signer.calls).toBe(1);
    const jwk = (await auth.jwks()).keys[0]!;
    expect(jwk).toMatchObject({ kty: "EC", crv: "P-256", alg: "ES256", use: "sig" });
    expect(jwk.kid).toBe(await jwkThumbprint(jwk));
    expect(decodeJson(token.split(".")[0]!).kid).toBe(jwk.kid);
    expect(await auth.verifyToken(token)).toMatchObject({ sub: "u" });
    const [h, p, s] = token.split(".") as [string, string, string];
    expect(nodeVerify("sha256", Buffer.from(`${h}.${p}`), { key: createPublicKey({ key: jwk as any, format: "jwk" }), dsaEncoding: "ieee-p1363" }, Buffer.from(s, "base64url"))).toBe(true);
  });

  it("signs EdDSA with an explicit kid", async () => {
    const pair = generateKeyPairSync("ed25519");
    const signer: ExternalSigner = {
      alg: "EdDSA",
      kid: "kms-1",
      publicKey: new Uint8Array(Buffer.from((pair.publicKey.export({ format: "jwk" }) as { x: string }).x, "base64url")),
      sign: async (m) => new Uint8Array(nodeSign(null, m, pair.privateKey)),
    };
    const auth = tokens([signer]);
    expect(await auth.verifyToken(await auth.issueToken({ subject: "u" }))).toMatchObject({ sub: "u" });
    expect((await auth.jwks()).keys[0]).toMatchObject({ kty: "OKP", kid: "kms-1" });
  });

  it("signs ML-DSA-65 through mlDsa()", async () => {
    const scheme = mlDsa().signature!("ML-DSA-65")!;
    const pair = await scheme.generateKey!();
    const signer: ExternalSigner = { alg: "ML-DSA-65", publicKey: pair.publicKey, sign: async (m) => scheme.sign!(pair.privateKey, m) };
    const auth = tokens([signer]);
    const token = await auth.issueToken({ subject: "u" });
    expect(await auth.verifyToken(token)).toMatchObject({ sub: "u" });
    expect((await auth.jwks({ postQuantum: true })).keys).toHaveLength(1);
  });

  it("can sign first and be followed by JWK entries", async () => {
    const signer = es256Signer("ieee-p1363", "ext");
    const old = await key("EdDSA");
    const oldToken = await tokens([old.privateJwk]).issueToken({ subject: "u" });
    const auth = tokens([signer, old.publicJwk]);
    expect(await auth.verifyToken(oldToken)).not.toBeNull();
    expect(decodeJson((await auth.issueToken({ subject: "u" })).split(".")[0]!).kid).toBe("ext");
  });

  it("explains that ES256 signers must return raw r||s", async () => {
    const auth = tokens([es256Signer("der")]);
    const err = await auth.issueToken({ subject: "u" }).catch((e) => e);
    expect(err).toBeInstanceOf(AuthError);
    expect(err.code).toBe("SigningFailed");
    expect(err.message).toMatch(/DER/);
    expect(err.message).toMatch(/r\|\|s/);
  });

  it("rejects a signature of the wrong size and bad signer definitions", async () => {
    const bad: ExternalSigner = { ...es256Signer(), sign: async () => new Uint8Array(10) };
    const err = await tokens([bad]).issueToken({ subject: "u" }).catch((e) => e);
    expect(err.message).toMatch(/10 bytes/);
    const shortKey: ExternalSigner = { ...es256Signer(), publicKey: new Uint8Array(33) };
    expect((await tokens([shortKey]).jwks().catch((e) => e)).code).toBe("InvalidSigningKey");
    const rsa = { alg: "RS256", publicKey: new Uint8Array(10), sign: async () => new Uint8Array() } as any;
    expect((await tokens([rsa]).jwks().catch((e) => e)).code).toBe("InvalidSigningKey");
  });
});

describe("issueToken without a subject", () => {
  const users: Record<string, { id: string }> = { "ada@example.com": { id: "user-42" } };

  async function scoped(auth: AuthInstance, cookies: Map<string, string>) {
    const header = [...cookies.entries()].map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join("; ");
    const ctx = { url: "/x", method: "POST", headers: new Headers({ host: "localhost:3000", cookie: header }), cookies: { set() {}, delete() {} } };
    return <T>(fn: () => Promise<T>) => actionStore.run(ctx, fn);
  }

  it("uses the signed-in user of the request scope", async () => {
    const k = await key("EdDSA");
    const client = new Client(
      makeAuth({ providers: [credentials({ authorize: async (c) => users[c.email ?? ""] ?? null })], tokens: { keys: [k.privateJwk] } }),
    );
    await client.post("/api/auth/callback/credentials", { email: "ada@example.com" });
    expect(client.jar.size).toBeGreaterThan(0);
    const run = await scoped(client.auth, client.jar);
    const token = await run(() => client.auth.issueToken({ claims: { role: "x" } }));
    expect(await client.auth.verifyToken(token)).toMatchObject({ sub: "user-42", role: "x" });
  });

  it("throws Unauthenticated in a scope without a session", async () => {
    const k = await key("EdDSA");
    const auth = makeAuth({ tokens: { keys: [k.privateJwk] } });
    const run = await scoped(auth, new Map());
    const err = await run(() => auth.issueToken()).catch((e) => e);
    expect(err).toBeInstanceOf(AuthError);
    expect(err.code).toBe("Unauthenticated");
    expect(err.status).toBe(401);
  });

  it("asks for a request scope outside one, but an explicit subject needs none", async () => {
    const k = await key("EdDSA");
    const auth = makeAuth({ tokens: { keys: [k.privateJwk] } });
    const err = await auth.issueToken().catch((e) => e);
    expect(err.code).toBe("Configuration");
    expect(err.message).toMatch(/request scope/);
    expect(err.message).toMatch(/issueToken/);
    expect(await auth.issueToken({ subject: "s" })).toContain(".");
  });
});

describe("JWKS route", () => {
  const get = (auth: AuthInstance, path: string, init?: RequestInit) => auth.handlers.GET(new Request(ORIGIN + path, init));
  const PUBLIC = new Set(["kty", "crv", "x", "y", "pub", "kid", "alg", "use"]);

  it("serves the public set with the right headers", async () => {
    const ed = await key("EdDSA");
    const ec = await key("ES256");
    const pq = await key("ML-DSA-44");
    const auth = tokens([ed.privateJwk, ec.privateJwk, pq.privateJwk]);
    const res = await get(auth, "/api/auth/jwks");
    expect(res.status).toBe(200);
    expect(res.headers.get("content-type")).toBe("application/jwk-set+json");
    expect(res.headers.get("cache-control")).toBe("public, max-age=300");
    expect(res.headers.getSetCookie()).toEqual([]);
    const text = await res.text();
    const body = JSON.parse(text) as { keys: JsonWebKeyLike[] };
    expect(body.keys).toEqual([ed.publicJwk, ec.publicJwk, pq.publicJwk]);
    for (const k of body.keys) for (const name of Object.keys(k)) expect(PUBLIC.has(name), name).toBe(true);
    for (const priv of [ed, ec, pq]) expect(text).not.toContain(secretOf(priv.privateJwk));
    expect(JSON.stringify(await auth.jwks())).toBe(text);
  });

  it("is a 404 without keys, when disabled, for other methods and unknown paths", async () => {
    const k = await key("EdDSA");
    expect((await get(makeAuth(), "/api/auth/jwks")).status).toBe(404);
    expect((await get(tokens([k.privateJwk], { jwks: { enabled: false } }), "/api/auth/jwks")).status).toBe(404);
    const auth = tokens([k.privateJwk]);
    expect((await auth.handlers.POST(new Request(`${ORIGIN}/api/auth/jwks`, { method: "POST" }))).status).toBe(404);
    expect((await get(auth, "/api/auth/jwks/pq")).status).toBe(404);
    expect((await get(auth, "/api/auth/jwks/other")).status).toBe(404);
    expect((await get(auth, "/api/auth/jwks/pq/x")).status).toBe(404);
    expect((await get(auth, "/api/other/jwks")).status).toBe(404);
  });

  it("reports invalid keys as a 500 without key material", async () => {
    const k = await key("EdDSA");
    const res = await get(tokens([{ ...k.privateJwk, x: "AAAA" }]), "/api/auth/jwks");
    expect(res.status).toBe(500);
    expect(await res.text()).not.toContain(secretOf(k.privateJwk));
  });

  it("splits post-quantum keys when asked", async () => {
    const ed = await key("EdDSA");
    const pq = await key("ML-DSA-65");
    const split = tokens([ed.privateJwk, pq.privateJwk], { jwks: { separatePostQuantum: true } });
    expect(((await (await get(split, "/api/auth/jwks")).json()) as any).keys).toEqual([ed.publicJwk]);
    const pqRes = await get(split, "/api/auth/jwks/pq");
    expect(pqRes.headers.get("content-type")).toBe("application/jwk-set+json");
    expect(((await pqRes.json()) as any).keys).toEqual([pq.publicJwk]);
    const joined = tokens([ed.privateJwk, pq.privateJwk]);
    expect(((await (await get(joined, "/api/auth/jwks")).json()) as any).keys).toEqual([ed.publicJwk, pq.publicJwk]);
    const classicalOnly = tokens([ed.privateJwk], { jwks: { separatePostQuantum: true } });
    expect(((await (await get(classicalOnly, "/api/auth/jwks/pq")).json()) as any).keys).toEqual([]);
  });

  it("honors a custom basePath", async () => {
    const k = await key("EdDSA");
    const auth = makeAuth({ basePath: "/auth", tokens: { keys: [k.privateJwk] } });
    expect((await get(auth, "/auth/jwks")).status).toBe(200);
    expect((await get(auth, "/other/jwks")).status).toBe(404);
  });

  it("needs no session, CSRF, secret or trusted host, and is not blocked by protect rules", async () => {
    const k = await key("EdDSA");
    const guarded = makeAuth({ protect: [{ source: "/**" }], tokens: { keys: [k.privateJwk] } });
    const res = await get(guarded, "/api/auth/jwks");
    expect(res.status).toBe(200);
    expect(await guarded.middleware(new Request(`${ORIGIN}/api/auth/jwks`))).toBeUndefined();
    const blocked = await guarded.middleware(new Request(`${ORIGIN}/dashboard`));
    expect(blocked?.status).toBe(302);
    const noSecret = defineAuth({ crypto: { providers: testProviders() }, tokens: { keys: [k.privateJwk] } });
    vi.stubEnv("AUTH_SECRET", "");
    expect((await get(noSecret, "/api/auth/jwks")).status).toBe(200);
  });

  it("serves keys other services can verify with", async () => {
    const k = await key("ES256");
    const auth = tokens([k.privateJwk]);
    const set = await (await get(auth, "/api/auth/jwks")).json();
    const verify = createTokenVerifier({ jwks: set as any, algorithms: ["ES256"], clockTolerance: 5 });
    expect(await verify(await auth.issueToken({ subject: "svc" }))).toMatchObject({ sub: "svc" });
  });
});

describe("createTokenVerifier", () => {
  async function fixture() {
    const ed = await key("EdDSA");
    const ec = await key("ES256");
    const auth = tokens([ed.privateJwk, ec.privateJwk], { issuer: "https://issuer.test", audience: "api" });
    return { ed, ec, auth, set: await auth.jwks() };
  }

  it("requires an allowlist", async () => {
    const { set } = await fixture();
    expect(() => createTokenVerifier({ jwks: set } as any)).toThrow(/algorithms/);
    expect(() => createTokenVerifier({ jwks: set, algorithms: [] })).toThrow(/algorithms/);
    expect(() => createTokenVerifier({ jwks: set, algorithms: ["HS256" as any] })).toThrow(/unsupported algorithm/);
  });

  it("throws at creation when an allowed algorithm has no provider", async () => {
    const { set } = await fixture();
    let error: unknown;
    try {
      createTokenVerifier({ jwks: set, algorithms: ["EdDSA", "ML-DSA-65"] });
    } catch (err) {
      error = err;
    }
    expect(error).toBeInstanceOf(AuthError);
    expect((error as AuthError).code).toBe("UnsupportedAlgorithm");
    expect((error as AuthError).message).toContain("ML-DSA-65");
    expect((error as AuthError).message).toContain("@krate/auth/pqc");
    expect(() => createTokenVerifier({ jwks: set, algorithms: ["EdDSA", "ML-DSA-65"], crypto: [PQC] })).not.toThrow();
  });

  it("verifies against a static set, honoring the allowlist, issuer and audience", async () => {
    const { auth, set } = await fixture();
    const token = await auth.issueToken({ subject: "u" });
    const verify = createTokenVerifier({ jwks: set, algorithms: ["EdDSA", "ES256"], issuer: "https://issuer.test", audience: "api" });
    expect(await verify(token)).toMatchObject({ sub: "u", iss: "https://issuer.test" });
    expect(await createTokenVerifier({ jwks: set, algorithms: ["ES256"] })(token)).toBeNull();
    expect(await createTokenVerifier({ jwks: set, algorithms: ["EdDSA"], issuer: "https://other.test" })(token)).toBeNull();
    expect(await createTokenVerifier({ jwks: set, algorithms: ["EdDSA"], audience: "web" })(token)).toBeNull();
    expect(await createTokenVerifier({ jwks: set, algorithms: ["EdDSA"] })("garbage")).toBeNull();
  });

  it("accepts a function source and a PQ set with a provider", async () => {
    const pq = await key("ML-DSA-65");
    const auth = tokens([pq.privateJwk]);
    const token = await auth.issueToken({ subject: "u" });
    const source = vi.fn(async () => await auth.jwks());
    const verify = createTokenVerifier({ jwks: source, algorithms: ["ML-DSA-65"], crypto: [...testProviders(), PQC] });
    expect(await verify(token)).toMatchObject({ sub: "u" });
    expect(await verify(token)).toMatchObject({ sub: "u" });
    expect(source).toHaveBeenCalledTimes(1);
    const set = await auth.jwks();
    expect(() => createTokenVerifier({ jwks: set, algorithms: ["ML-DSA-65"], crypto: [] })).toThrow(/ML-DSA-65/);
  });

  describe("URL source", () => {
    const URL_ = "https://issuer.test/api/auth/jwks";

    function server(initial: unknown) {
      let body: unknown = initial;
      const fetchMock = vi.fn(async (_url: string | URL | Request, _init?: RequestInit) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/jwk-set+json" } }));
      return { fetch: fetchMock as unknown as typeof fetch, mock: fetchMock, serve: (b: unknown) => (body = b) };
    }

    it("fetches once and caches for cacheTtl", async () => {
      vi.useFakeTimers({ toFake: ["Date"] });
      const { auth, set } = await fixture();
      const s = server(set);
      const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA", "ES256"], fetch: s.fetch, cacheTtl: 100 });
      const token = await auth.issueToken({ subject: "u" });
      expect(await verify(token)).not.toBeNull();
      expect(await verify(token)).not.toBeNull();
      expect(s.mock).toHaveBeenCalledTimes(1);
      expect(s.mock.mock.calls[0]![0]).toBe(URL_);
      vi.setSystemTime(Date.now() + 101_000);
      expect(await verify(await auth.issueToken({ subject: "u" }))).not.toBeNull();
      expect(s.mock).toHaveBeenCalledTimes(2);
    });

    it("refetches once for an unknown kid, then waits out the cooldown", async () => {
      vi.useFakeTimers({ toFake: ["Date"] });
      const old = await key("EdDSA");
      const fresh = await key("EdDSA");
      const third = await key("EdDSA");
      const oldAuth = tokens([old.privateJwk]);
      const freshAuth = tokens([fresh.privateJwk]);
      const thirdAuth = tokens([third.privateJwk]);
      const s = server(await oldAuth.jwks());
      const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: s.fetch });
      expect(await verify(await oldAuth.issueToken({ subject: "u" }))).not.toBeNull();
      expect(s.mock).toHaveBeenCalledTimes(1);

      s.serve({ keys: [old.publicJwk, fresh.publicJwk] });
      const freshToken = await freshAuth.issueToken({ subject: "u" });
      expect(await verify(freshToken)).toBeNull();
      expect(s.mock).toHaveBeenCalledTimes(1);

      vi.setSystemTime(Date.now() + 31_000);
      expect(await verify(freshToken)).not.toBeNull();
      expect(s.mock).toHaveBeenCalledTimes(2);

      const thirdToken = await thirdAuth.issueToken({ subject: "u" });
      expect(await verify(thirdToken)).toBeNull();
      expect(await verify(thirdToken)).toBeNull();
      expect(s.mock).toHaveBeenCalledTimes(2);
      vi.setSystemTime(Date.now() + 31_000);
      s.serve({ keys: [third.publicJwk] });
      expect(await verify(thirdToken)).not.toBeNull();
      expect(s.mock).toHaveBeenCalledTimes(3);
    });

    it("shares one in-flight fetch between concurrent verifications", async () => {
      const { auth, set } = await fixture();
      const s = server(set);
      const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA", "ES256"], fetch: s.fetch });
      const token = await auth.issueToken({ subject: "u" });
      const results = await Promise.all([verify(token), verify(token), verify(token)]);
      expect(results.every((r) => r !== null)).toBe(true);
      expect(s.mock).toHaveBeenCalledTimes(1);
    });

    it("rejects non-https URLs except localhost", async () => {
      const { set } = await fixture();
      for (const bad of ["http://issuer.test/jwks", "ftp://issuer.test/jwks", "file:///etc/jwks", "not a url"]) {
        expect(() => createTokenVerifier({ jwks: bad, algorithms: ["EdDSA"] }), bad).toThrow(AuthError);
      }
      for (const ok of ["https://issuer.test/jwks", "http://localhost:3000/api/auth/jwks", "http://127.0.0.1/jwks", "http://[::1]:8080/jwks"]) {
        expect(() => createTokenVerifier({ jwks: ok, algorithms: ["EdDSA"], fetch: server(set).fetch }), ok).not.toThrow();
      }
    });

    it("returns null instead of throwing when the fetch fails, and recovers", async () => {
      vi.useFakeTimers({ toFake: ["Date"] });
      const { auth, set } = await fixture();
      let fail = true;
      const fetchMock = vi.fn(async () => {
        if (fail) throw new Error("network down");
        return Response.json(set);
      });
      const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: fetchMock as unknown as typeof fetch });
      const token = await auth.issueToken({ subject: "u" });
      expect(await verify(token)).toBeNull();
      expect(await verify(token)).toBeNull();
      expect(fetchMock).toHaveBeenCalledTimes(1);
      fail = false;
      vi.setSystemTime(Date.now() + 31_000);
      expect(await verify(token)).not.toBeNull();
    });

    it("rejects non-OK responses, malformed bodies and redirects off", async () => {
      const { auth } = await fixture();
      const token = await auth.issueToken({ subject: "u" });
      const bad = vi.fn(async () => new Response("nope", { status: 500 }));
      expect(await createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: bad as unknown as typeof fetch })(token)).toBeNull();
      const junk = vi.fn(async () => new Response("<html>", { status: 200 }));
      expect(await createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: junk as unknown as typeof fetch })(token)).toBeNull();
      const spy = vi.fn(async () => Response.json({ keys: [] }));
      await createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: spy as unknown as typeof fetch })(token);
      expect((spy.mock.calls[0] as any)[1].redirect).toBe("error");
    });
  });

  it("ignores keys it does not understand instead of failing the set", async () => {
    const { auth, ed } = await fixture();
    const token = await auth.issueToken({ subject: "u" });
    const x25519 = generateKeyPairSync("x25519").publicKey.export({ format: "jwk" });
    const p384 = generateKeyPairSync("ec", { namedCurve: "P-384" }).publicKey.export({ format: "jwk" });
    const set = {
      keys: [
        { kty: "oct", k: "AAAA" },
        { kty: "OKP", crv: "Ed448", x: "AAAA" },
        x25519,
        p384,
        { ...ed.publicJwk, kid: "enc", use: "enc" },
        { kty: "AKP", alg: "ML-DSA-65", pub: "AAAA", kid: "pq" },
        { kty: "AKP", alg: "ML-DSA-65", pub: "AAAA", kid: "pq2" },
        { kty: "RSA", n: "AQAB", e: "AQAB", kid: "tiny" },
        null,
        "string",
        42,
        { ...ed.publicJwk, alg: "ES256", kid: "mislabeled" },
        ed.publicJwk,
      ],
    };
    const verify = createTokenVerifier({ jwks: set as any, algorithms: ["EdDSA", "RS256", "ML-DSA-65"], crypto: [PQC] });
    expect(await verify(token)).toMatchObject({ sub: "u" });
  });

  it("will not use a key labeled for another algorithm", async () => {
    const { ed, auth } = await fixture();
    const token = await auth.issueToken({ subject: "u" });
    const set = { keys: [{ ...ed.publicJwk, alg: "ES256" }] };
    expect(await createTokenVerifier({ jwks: set as any, algorithms: ["EdDSA", "ES256"] })(token)).toBeNull();
  });

  describe("RS256", () => {
    const rsa = (bits: number) => generateKeyPairSync("rsa", { modulusLength: bits });
    function rsaToken(priv: KeyObject, header: Record<string, unknown>, payload = claims()): string {
      const input = `${b64u(JSON.stringify(header))}.${b64u(JSON.stringify(payload))}`;
      return `${input}.${b64u(nodeSign("sha256", Buffer.from(input), priv))}`;
    }

    it("verifies a node:crypto RS256 token and enforces the claims", async () => {
      const pair = rsa(2048);
      const jwk = { ...(pair.publicKey.export({ format: "jwk" }) as object), kid: "rsa-1", alg: "RS256", use: "sig" };
      const verify = createTokenVerifier({ jwks: { keys: [jwk as any] }, algorithms: ["RS256"] });
      expect(await verify(rsaToken(pair.privateKey, { alg: "RS256", kid: "rsa-1" }))).toMatchObject({ sub: "u1" });
      expect(await verify(rsaToken(pair.privateKey, { alg: "RS256" }))).toMatchObject({ sub: "u1" });
      expect(await verify(rsaToken(pair.privateKey, { alg: "RS256", kid: "nope" }))).toBeNull();
      expect(await verify(rsaToken(pair.privateKey, { alg: "RS256", kid: "rsa-1" }, claims({ exp: now() - 100 })))).toBeNull();
      const other = rsa(2048);
      expect(await verify(rsaToken(other.privateKey, { alg: "RS256", kid: "rsa-1" }))).toBeNull();
      const good = rsaToken(pair.privateKey, { alg: "RS256", kid: "rsa-1" });
      const [h, p, s] = good.split(".") as [string, string, string];
      const tampered = Buffer.from(s, "base64url");
      tampered[10] ^= 1;
      expect(await verify(`${h}.${p}.${b64u(tampered)}`)).toBeNull();
      expect(await createTokenVerifier({ jwks: { keys: [jwk as any] }, algorithms: ["EdDSA"] })(good)).toBeNull();
    });

    it("refuses a 1024-bit RSA key", async () => {
      const pair = rsa(1024);
      const jwk = { ...(pair.publicKey.export({ format: "jwk" }) as object), kid: "weak" };
      const verify = createTokenVerifier({ jwks: { keys: [jwk as any] }, algorithms: ["RS256"] });
      expect(await verify(rsaToken(pair.privateKey, { alg: "RS256", kid: "weak" }))).toBeNull();
    });

    it("is not fooled by HS256 keyed with the RSA public key", async () => {
      const pair = rsa(2048);
      const jwk = { ...(pair.publicKey.export({ format: "jwk" }) as object), kid: "rsa-1" };
      const pem = pair.publicKey.export({ type: "spki", format: "pem" }) as string;
      const der = pair.publicKey.export({ type: "spki", format: "der" });
      const verify = createTokenVerifier({ jwks: { keys: [jwk as any] }, algorithms: ["RS256"] });
      for (const secret of [pem, der]) {
        const input = `${b64u(JSON.stringify({ alg: "HS256", kid: "rsa-1" }))}.${b64u(JSON.stringify(claims()))}`;
        expect(await verify(`${input}.${b64u(createHmac("sha256", secret).update(input).digest())}`)).toBeNull();
      }
    });

    it("cannot be a signing key in the ring", async () => {
      const pair = rsa(2048);
      const jwk = pair.publicKey.export({ format: "jwk" });
      const err = await tokens([jwk as any]).jwks().catch((e) => e);
      expect(err.code).toBe("InvalidSigningKey");
    });
  });
});

describe("token size", () => {
  it("an ML-DSA-65 token is about 4.7k characters, too big for a cookie", async () => {
    const k = await key("ML-DSA-65");
    const token = await tokens([k.privateJwk], { issuer: "https://issuer.test", audience: "api" }).issueToken({ subject: "user-1", claims: { role: "admin" } });
    expect(token.length).toBeGreaterThanOrEqual(4400);
    expect(token.length).toBeLessThanOrEqual(5200);
    const small = await tokens([(await key("EdDSA")).privateJwk]).issueToken({ subject: "user-1" });
    expect(small.length).toBeLessThan(400);
  });
});

describe("numeric option validation", () => {
  const set = { keys: [] };
  const bad: unknown[] = [Number.NaN, "5", Infinity, -Infinity, -1, null];

  it("createTokenVerifier rejects a non-finite or negative clockTolerance, cacheTtl and maxStale", () => {
    for (const name of ["clockTolerance", "cacheTtl", "maxStale"]) {
      for (const value of bad) {
        const make = () => createTokenVerifier({ jwks: set, algorithms: ["EdDSA"], [name]: value } as any);
        expect(make, `${name}=${String(value)}`).toThrow(AuthError);
        expect(make, `${name}=${String(value)}`).toThrow(name);
      }
      expect(() => createTokenVerifier({ jwks: set, algorithms: ["EdDSA"], [name]: 0 } as any)).not.toThrow();
    }
  });

  it("resolveConfig rejects bad tokens.clockTolerance and tokens.maxAge synchronously", () => {
    for (const value of bad) {
      expect(() => resolveConfig({ tokens: { clockTolerance: value as any } }), `clockTolerance=${String(value)}`).toThrow(/tokens\.clockTolerance/);
    }
    for (const value of [...bad, 0]) {
      expect(() => resolveConfig({ tokens: { maxAge: value as any } }), `maxAge=${String(value)}`).toThrow(/tokens\.maxAge/);
    }
    expect(() => resolveConfig({ tokens: { clockTolerance: 0, maxAge: 60 } })).not.toThrow();
    try {
      resolveConfig({ tokens: { clockTolerance: Number.NaN } });
    } catch (err) {
      expect((err as AuthError).code).toBe("Configuration");
    }
  });

  it("issueToken rejects a bad per-call maxAge", async () => {
    const k = await key("EdDSA");
    const auth = tokens([k.privateJwk]);
    for (const value of [Number.NaN, "60", Infinity, -5, 0]) {
      await expect(auth.issueToken({ subject: "u", maxAge: value as any }), String(value)).rejects.toMatchObject({ code: "Configuration", message: expect.stringContaining("maxAge") });
    }
  });

  it("checkClaims treats a non-finite tolerance as 0, so an expired token stays expired", () => {
    const expired = JSON.stringify({ exp: now() - 10 });
    for (const tolerance of [Number.NaN, Infinity, -Infinity, "60" as any, undefined as any]) {
      expect(checkClaims(expired, { clockTolerance: tolerance }), String(tolerance)).toBeNull();
    }
    expect(checkClaims(expired, { clockTolerance: 60 })).not.toBeNull();
  });
});

describe("jwkThumbprint on prototype keys", () => {
  it("throws InvalidJwk for kty values that name Object.prototype members", async () => {
    for (const kty of ["constructor", "toString", "__proto__", "hasOwnProperty", "valueOf"]) {
      await expect(jwkThumbprint({ kty }), kty).rejects.toMatchObject({ code: "InvalidJwk" });
    }
  });
});

describe("failed initialisation is retried", () => {
  it("retries a key ring whose provider failed once", async () => {
    const k = await key("EdDSA");
    const base = NODE.signature!("EdDSA")!;
    let failures = 1;
    const flaky: CryptoProvider = {
      name: "flaky",
      signature: (alg) =>
        alg === "EdDSA"
          ? {
              ...base,
              generateKey: async (seed) => {
                if (failures-- > 0) throw new Error("transient");
                return base.generateKey!(seed);
              },
            }
          : undefined,
    };
    const auth = tokens([k.privateJwk], {}, [flaky, ...testProviders(), PQC]);
    await expect(auth.issueToken({ subject: "u" })).rejects.toMatchObject({ code: "InvalidSigningKey" });
    const token = await auth.issueToken({ subject: "u" });
    expect(await auth.verifyToken(token)).toMatchObject({ sub: "u" });
  });
});

describe("remote JWKS hardening", () => {
  const URL_ = "https://issuer.test/api/auth/jwks";

  it("caps the body by bytes read, not by content-length", async () => {
    const k = await key("EdDSA");
    const auth = tokens([k.privateJwk]);
    const token = await auth.issueToken({ subject: "u" });
    let cancelled = false;
    let sent = 0;
    const oversized = new Response(
      new ReadableStream<Uint8Array>({
        pull(controller) {
          sent += 256 * 1024;
          controller.enqueue(new Uint8Array(256 * 1024).fill(0x20));
          if (sent > 64 * 1024 * 1024) controller.close();
        },
        cancel() {
          cancelled = true;
        },
      }),
      { status: 200, headers: { "content-length": "10" } },
    );
    const fetchMock = vi.fn(async () => oversized);
    const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: fetchMock as unknown as typeof fetch });
    expect(await verify(token)).toBeNull();
    expect(cancelled).toBe(true);
    expect(sent).toBeLessThan(8 * 1024 * 1024);
  });

  it("falls back to text() when the response has no body stream", async () => {
    const k = await key("EdDSA");
    const auth = tokens([k.privateJwk]);
    const token = await auth.issueToken({ subject: "u" });
    const body = JSON.stringify(await auth.jwks());
    const res = { ok: true, status: 200, headers: new Headers(), body: null, text: async () => body } as unknown as Response;
    const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: (async () => res) as unknown as typeof fetch });
    expect(await verify(token)).toMatchObject({ sub: "u" });
    const huge = { ...res, text: async () => " ".repeat(1024 * 1024 + 1) } as unknown as Response;
    const refused = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: (async () => huge) as unknown as typeof fetch });
    expect(await refused(token)).toBeNull();
  });

  it("stops trusting a cached set once cacheTtl + maxStale has passed while refreshes fail", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const k = await key("EdDSA");
    const auth = tokens([k.privateJwk]);
    const set = await auth.jwks();
    let up = true;
    const fetchMock = vi.fn(async () => {
      if (!up) throw new Error("unreachable");
      return new Response(JSON.stringify(set), { status: 200 });
    });
    const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: fetchMock as unknown as typeof fetch, cacheTtl: 100, maxStale: 200, clockTolerance: 100_000 });
    const token = await auth.issueToken({ subject: "u" });
    expect(await verify(token)).not.toBeNull();

    up = false;
    vi.setSystemTime(Date.now() + 150_000);
    expect(await verify(token), "stale but within maxStale").not.toBeNull();
    expect(fetchMock).toHaveBeenCalledTimes(2);

    vi.setSystemTime(Date.now() + 160_000);
    expect(await verify(token), "past cacheTtl + maxStale").toBeNull();

    up = true;
    vi.setSystemTime(Date.now() + 31_000);
    expect(await verify(token), "recovered").not.toBeNull();
  });

  it("defaults maxStale to an hour", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const k = await key("EdDSA");
    const auth = tokens([k.privateJwk]);
    const set = await auth.jwks();
    let up = true;
    const fetchMock = vi.fn(async () => {
      if (!up) throw new Error("unreachable");
      return new Response(JSON.stringify(set), { status: 200 });
    });
    const verify = createTokenVerifier({ jwks: URL_, algorithms: ["EdDSA"], fetch: fetchMock as unknown as typeof fetch, clockTolerance: 1_000_000 });
    const token = await auth.issueToken({ subject: "u" });
    expect(await verify(token)).not.toBeNull();
    up = false;
    vi.setSystemTime(Date.now() + (300 + 3500) * 1000);
    expect(await verify(token)).not.toBeNull();
    vi.setSystemTime(Date.now() + 200 * 1000);
    expect(await verify(token)).toBeNull();
  });
});
