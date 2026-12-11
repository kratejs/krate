import { describe, expect, it, vi } from "vitest";
import { resolveConfig } from "./config";
import { b64urlDecode, b64urlDecodeString, b64urlEncode, fromHex, hex, timingSafeEqual, utf8 } from "./bytes";
import { ResponseCookies, defaultCookies, parseCookies, readChunked, serializeCookie } from "./cookies";
import { createCsrfToken, decodeToken, deriveKey, encodeToken, keyId, sealString, unsealString, verifyCsrfCookie } from "./crypto";
import { testSuite } from "./test-utils";

describe("bytes", () => {
  it("round-trips base64url for every length", () => {
    for (let n = 0; n < 40; n++) {
      const data = new Uint8Array(n).map((_, i) => (i * 37 + n) & 0xFF);
      const enc = b64urlEncode(data);
      expect(enc).not.toMatch(/[+/=]/);
      expect(Array.from(b64urlDecode(enc))).toEqual(Array.from(data));
    }
  });

  it("matches the Buffer implementation", () => {
    const data = new Uint8Array([251, 255, 254, 0, 1, 2, 3, 250]);
    expect(b64urlEncode(data)).toBe(Buffer.from(data).toString("base64url"));
    expect(b64urlEncode("hello world")).toBe("aGVsbG8gd29ybGQ");
  });

  it("rejects invalid base64url", () => {
    expect(() => b64urlDecode("ab$d")).toThrow();
  });

  it("round-trips hex", () => {
    expect(hex(fromHex("00ff10ab"))).toBe("00ff10ab");
    expect(() => fromHex("abc")).toThrow();
    expect(() => fromHex("zz")).toThrow();
  });

  it("compares in constant time semantics", () => {
    expect(timingSafeEqual("abc", "abc")).toBe(true);
    expect(timingSafeEqual("abc", "abd")).toBe(false);
    expect(timingSafeEqual("abc", "abcd")).toBe(false);
  });
});

describe("tokens", () => {
  const secret = "a-secret-of-reasonable-length";

  it("encodes and decodes claims", async () => {
    const token = await encodeToken({ token: { sub: "u1", name: "Ada" }, secret, salt: "session", maxAge: 60 });
    expect(token.split(".")).toHaveLength(5);
    const claims = await decodeToken({ token, secret, salt: "session" });
    expect(claims).toMatchObject({ sub: "u1", name: "Ada" });
    expect(typeof claims?.exp).toBe("number");
    expect(claims?.jti).toBeTruthy();
  });

  it("does not leak claims in the token", async () => {
    const token = await encodeToken({ token: { email: "ada@example.com" }, secret, salt: "session" });
    expect(token).not.toContain("ada");
    expect(Buffer.from(token.split(".")[3]!, "base64url").toString()).not.toContain("ada@example.com");
  });

  it("rejects a different salt, secret or tampered token", async () => {
    const token = await encodeToken({ token: { sub: "u1" }, secret, salt: "session" });
    expect(await decodeToken({ token, secret, salt: "other" })).toBeNull();
    expect(await decodeToken({ token, secret: "another-secret", salt: "session" })).toBeNull();
    const parts = token.split(".");
    parts[3] = b64urlEncode(new Uint8Array(b64urlDecode(parts[3]!)).map((b) => b ^ 1));
    expect(await decodeToken({ token: parts.join("."), secret, salt: "session" })).toBeNull();
    parts[0] = b64urlEncode('{"alg":"none"}');
    expect(await decodeToken({ token: parts.join("."), secret, salt: "session" })).toBeNull();
  });

  it("rejects expired tokens", async () => {
    const now = Date.now();
    const token = await encodeToken({ token: { sub: "u1" }, secret, salt: "s", maxAge: 10, now });
    expect(await decodeToken({ token, secret, salt: "s", now: now + 5000 })).not.toBeNull();
    expect(await decodeToken({ token, secret, salt: "s", now: now + 11000 })).toBeNull();
  });

  it("supports secret rotation", async () => {
    const old = await encodeToken({ token: { sub: "u1" }, secret: "old-secret", salt: "s" });
    expect(await decodeToken({ token: old, secret: ["new-secret", "old-secret"], salt: "s" })).toMatchObject({ sub: "u1" });
    expect(await decodeToken({ token: old, secret: ["new-secret"], salt: "s" })).toBeNull();
  });

  it("refuses to encode without a secret and ignores garbage input", async () => {
    await expect(encodeToken({ token: {}, secret: "", salt: "s" })).rejects.toThrow();
    for (const bad of [undefined, null, "", "a.b", "a.b.c.d.e", "....."]) {
      expect(await decodeToken({ token: bad as string, secret, salt: "s" })).toBeNull();
    }
  });

  it("seals and unseals strings", async () => {
    const sealed = await sealString(testSuite, "JBSWY3DPEHPK3PXP", secret, "totp");
    expect(sealed).not.toContain("JBSWY");
    expect(await unsealString(testSuite, sealed, secret, "totp")).toBe("JBSWY3DPEHPK3PXP");
    expect(await unsealString(testSuite, sealed, secret, "other")).toBeNull();
    expect(await unsealString(testSuite, sealed, "wrong", "totp")).toBeNull();
    expect(await unsealString(testSuite, "short", secret, "totp")).toBeNull();
    expect(await unsealString(testSuite, sealed, ["wrong", secret], "totp")).toBe("JBSWY3DPEHPK3PXP");
  });
});

describe("key ids", () => {
  const suite = testSuite;
  const secret = "key-id-secret-0123456789-abcdefghijkl";

  it("derives a stable 6 byte id from HKDF-SHA-256 with salt kid", async () => {
    const expected = b64urlEncode((await suite.hash("SHA-256").hkdf(utf8(secret), utf8("kid"), utf8("Krate Auth Key Id"), 32)).subarray(0, 6));
    expect(await keyId(suite, secret)).toBe(expected);
    expect(await keyId(suite, secret)).toBe(expected);
    expect(b64urlDecode(expected)).toHaveLength(6);
    expect(await keyId(suite, "another-secret-0123456789-abcdefghijkl")).not.toBe(expected);
  });

  it("puts the kid in the protected header", async () => {
    const token = await encodeToken({ crypto: suite, token: { sub: "u1" }, secret: ["new-secret", "old-secret"], salt: "s" });
    expect(JSON.parse(b64urlDecodeString(token.split(".")[0]!))).toEqual({ alg: "dir", enc: "A256GCM", typ: "JWT", kid: await keyId(suite, "new-secret") });
  });

  it("decodes with the secret that matches the kid, and with no other", async () => {
    const token = await encodeToken({ crypto: suite, token: { sub: "u1" }, secret: "old-secret", salt: "s" });
    expect(await decodeToken({ crypto: suite, token, secret: ["new-secret", "old-secret"], salt: "s" })).toMatchObject({ sub: "u1" });
    expect(await decodeToken({ crypto: suite, token, secret: ["new-secret"], salt: "s" })).toBeNull();
  });

  it("returns null when the header kid matches no secret, even if a secret would decrypt", async () => {
    const token = await encodeToken({ crypto: suite, token: { sub: "u1" }, secret, salt: "s" });
    const parts = token.split(".");
    // Rewriting the header changes the AAD too, so rebuild a token whose kid is wrong but whose AAD is consistent.
    const header = b64urlEncode(JSON.stringify({ alg: "dir", enc: "A256GCM", typ: "JWT", kid: "AAAAAAAA" }));
    const key = await deriveKey(suite, secret, "s");
    const iv = suite.randomBytes(12);
    const sealed = await suite.aead("A256GCM").seal(key, iv, utf8(JSON.stringify({ sub: "u1" })), utf8(header));
    const forged = [header, "", b64urlEncode(iv), b64urlEncode(sealed.subarray(0, -16)), b64urlEncode(sealed.subarray(-16))].join(".");
    expect(await decodeToken({ crypto: suite, token: forged, secret, salt: "s" })).toBeNull();
    expect(await decodeToken({ crypto: suite, token: parts.join("."), secret, salt: "s" })).toMatchObject({ sub: "u1" });
  });

  it("still decodes a token without a kid by trying every secret", async () => {
    const header = b64urlEncode(JSON.stringify({ alg: "dir", enc: "A256GCM", typ: "JWT" }));
    const iv = suite.randomBytes(12);
    const sealed = await suite.aead("A256GCM").seal(await deriveKey(suite, "old-secret", "s"), iv, utf8(JSON.stringify({ sub: "legacy" })), utf8(header));
    const legacy = [header, "", b64urlEncode(iv), b64urlEncode(sealed.subarray(0, -16)), b64urlEncode(sealed.subarray(-16))].join(".");
    expect(await decodeToken({ crypto: suite, token: legacy, secret: ["new-secret", "old-secret"], salt: "s" })).toMatchObject({ sub: "legacy" });
  });

  it("mints tokens the previous decoder accepts", async () => {
    // The previous implementation, reduced to its essentials: parse the header, require dir and A256GCM,
    // then AES-GCM open with the header string as AAD for each secret.
    async function previousDecode(token: string, secrets: string[], salt: string) {
      const [header, encryptedKey, ivPart, ctPart, tagPart] = token.split(".") as [string, string, string, string, string];
      if (token.split(".").length !== 5 || encryptedKey !== "") return null;
      const parsed = JSON.parse(b64urlDecodeString(header)) as { alg?: string; enc?: string };
      if (parsed.alg !== "dir" || parsed.enc !== "A256GCM") return null;
      const sealed = new Uint8Array([...b64urlDecode(ctPart), ...b64urlDecode(tagPart)]);
      for (const s of secrets) {
        try {
          const plain = await suite.aead("A256GCM").open(await deriveKey(suite, s, salt), b64urlDecode(ivPart), sealed, utf8(header));
          return JSON.parse(new TextDecoder().decode(plain)) as Record<string, unknown>;
        } catch {
          continue;
        }
      }
      return null;
    }
    const token = await encodeToken({ crypto: suite, token: { sub: "u9" }, secret: ["current-secret", "older-secret"], salt: "session" });
    expect(await previousDecode(token, ["older-secret", "current-secret"], "session")).toMatchObject({ sub: "u9" });
  });
});

describe("sealed strings", () => {
  const suite = testSuite;
  const secret = "seal-secret-0123456789-abcdefghijklmnop";

  it("uses the versioned k1 format with the prefix as AAD", async () => {
    const sealed = await sealString(suite, "totp-secret", secret, "totp");
    const [version, kid, body] = sealed.split(".") as [string, string, string];
    expect(sealed.split(".")).toHaveLength(3);
    expect(version).toBe("k1");
    expect(kid).toBe(await keyId(suite, secret));
    const bytes = b64urlDecode(body);
    const plain = await suite.aead("A256GCM").open(await deriveKey(suite, secret, "totp"), bytes.subarray(0, 12), bytes.subarray(12), utf8(`k1.${kid}`));
    expect(new TextDecoder().decode(plain)).toBe("totp-secret");
    const noAad = deriveKey(suite, secret, "totp").then((k) => suite.aead("A256GCM").open(k, bytes.subarray(0, 12), bytes.subarray(12)));
    await expect(noAad).rejects.toThrow();
  });

  it("rejects a rewritten prefix, an unknown version and a kid for another secret", async () => {
    const sealed = await sealString(suite, "totp-secret", secret, "totp");
    const [, kid, body] = sealed.split(".") as [string, string, string];
    expect(await unsealString(suite, `k2.${kid}.${body}`, secret, "totp")).toBeNull();
    expect(await unsealString(suite, `k1.${kid}.${body}.extra`, secret, "totp")).toBeNull();
    expect(await unsealString(suite, `k1.AAAAAAAA.${body}`, secret, "totp")).toBeNull();
    expect(await unsealString(suite, `.${kid}.${body}`, secret, "totp")).toBeNull();
  });

  it("selects the secret by kid during rotation", async () => {
    const sealed = await sealString(suite, "rotating", "old-seal-secret", "totp");
    expect(await unsealString(suite, sealed, ["new-seal-secret", "old-seal-secret"], "totp")).toBe("rotating");
    expect(await unsealString(suite, sealed, ["new-seal-secret"], "totp")).toBeNull();
  });

  it("opens the legacy format, which has no dot", async () => {
    const iv = suite.randomBytes(12);
    const sealed = await suite.aead("A256GCM").seal(await deriveKey(suite, secret, "totp"), iv, utf8("legacy-value"));
    const legacy = b64urlEncode(new Uint8Array([...iv, ...sealed]));
    expect(legacy).not.toContain(".");
    expect(await unsealString(suite, legacy, [secret], "totp")).toBe("legacy-value");
  });
});

describe("weak secrets", () => {
  it("logs one WeakSecret warning for a short secret and still resolves", () => {
    const warn = vi.fn();
    const config = resolveConfig({ secret: ["short", "a-long-enough-secret-0123456789-abcdef"], logger: { warn } });
    expect(config.secret).toEqual(["short", "a-long-enough-secret-0123456789-abcdef"]);
    expect(warn.mock.calls.filter((c) => c[0] === "WeakSecret")).toHaveLength(1);
  });

  it("stays quiet for secrets of 32 characters or more, or none", () => {
    const warn = vi.fn();
    resolveConfig({ secret: "x".repeat(32), logger: { warn } });
    resolveConfig({ secret: "", logger: { warn } });
    expect(warn).not.toHaveBeenCalled();
  });
});

describe("csrf", () => {
  it("verifies a cookie it issued", async () => {
    const { token, cookieValue } = await createCsrfToken(testSuite, "s3cret");
    expect(await verifyCsrfCookie(testSuite, cookieValue, "s3cret")).toEqual({ token, valid: true });
  });

  it("flags forged or foreign cookies", async () => {
    const { cookieValue } = await createCsrfToken(testSuite, "s3cret");
    expect((await verifyCsrfCookie(testSuite, cookieValue, "other"))?.valid).toBe(false);
    expect((await verifyCsrfCookie(testSuite, "abc|def", "s3cret"))?.valid).toBe(false);
    expect(await verifyCsrfCookie(testSuite, "nopipe", "s3cret")).toBeNull();
    expect(await verifyCsrfCookie(testSuite, undefined, "s3cret")).toBeNull();
  });
});

describe("cookies", () => {
  it("parses a Cookie header", () => {
    expect(parseCookies('a=1; b=hello%20world; c="q"; bad; =x')).toEqual({ a: "1", b: "hello world", c: "q" });
    expect(parseCookies(null)).toEqual({});
  });

  it("serializes attributes", () => {
    const c = serializeCookie("n", "v w", { httpOnly: true, secure: true, sameSite: "lax", maxAge: 60, domain: "example.com" });
    expect(c).toBe("n=v%20w; Path=/; Max-Age=60; Domain=example.com; HttpOnly; Secure; SameSite=Lax");
  });

  it("uses prefixed names only on secure origins", () => {
    const plain = defaultCookies({ secure: false });
    expect(plain.sessionToken.name).toBe("krate-auth.session-token");
    const secure = defaultCookies({ secure: true });
    expect(secure.sessionToken.name).toBe("__Secure-krate-auth.session-token");
    expect(secure.csrfToken.name).toBe("__Host-krate-auth.csrf-token");
    const withDomain = defaultCookies({ secure: true, domain: "example.com", prefix: "app" });
    expect(withDomain.csrfToken.name).toBe("__Secure-app.csrf-token");
    expect(withDomain.sessionToken.options.domain).toBe("example.com");
    expect(secure.pendingTwoFactor.options.maxAge).toBe(900);
  });

  it("chunks long values and cleans stale chunks", () => {
    const value = "x".repeat(9000);
    const jar = new ResponseCookies();
    jar.setChunked("sess", value, { path: "/" }, { "sess.5": "old", other: "keep" });
    const headers = new Headers();
    jar.apply(headers);
    const set = headers.getSetCookie();
    expect(set.filter((s) => s.startsWith("sess.")).length).toBeGreaterThanOrEqual(3);
    expect(set.some((s) => s.startsWith("sess.5=;"))).toBe(true);
    expect(set.some((s) => s.startsWith("other="))).toBe(false);
    const jarOut: Record<string, string> = {};
    for (const s of set) {
      const [pair] = s.split(";");
      const [k, v] = pair!.split("=");
      if (v) jarOut[k!] = v;
    }
    expect(readChunked(jarOut, "sess")).toBe(value);
  });

  it("keeps small values in one cookie and deletes old chunks", () => {
    const jar = new ResponseCookies();
    jar.setChunked("sess", "short", {}, { "sess.0": "a", "sess.1": "b" });
    const entries = jar.list();
    expect(entries[0]).toContain("sess=short");
    expect(entries.filter((e) => e.startsWith("sess.0=;") || e.startsWith("sess.1=;"))).toHaveLength(2);
    expect(readChunked({ sess: "one", "sess.0": "x" }, "sess")).toBe("one");
    expect(readChunked({}, "sess")).toBeUndefined();
  });
});
