// Fixtures captured from the pre-refactor implementation (dev, pure-JS only) with fixed inputs.
// Deterministic functions must match exactly; random-IV formats must still decode.
import { createDecipheriv } from "node:crypto";
import { describe, expect, it } from "vitest";
import { b64urlDecode, fromHex, hex, utf8 } from "../bytes";
import { createCsrfToken, decodeToken, deriveKey, encodeToken, hmacSha256, keyId, sealString, sha256Bytes, sha256Hex, unsealString, verifyCsrfCookie } from "../crypto";
import { appleClientSecret } from "../providers/apple-secret";
import { consumeBackupCode, hashBackupCode, hotp } from "../totp";
import { verifySignature } from "../webauthn";
import { node } from "./node";
import { createCryptoSuite } from "./suite";
import { webcrypto } from "./webcrypto";

const G = {
  secret: "golden-secret-0123456789-abcdefghij",
  deriveKey: "2cd38c734faae85c904e1a1ca2ec3ee5793b036ece02f2d58a8ff3efa02e6e2b",
  sha256Hex: "88f28f72a9bae05092bfc0452caea51bead337fe08458b0a5e8e89db2b7f9d87",
  hmac: "5031fe3d989c6d1537a013fa6e739da23463fdaec3b70137d828e36ace221bd0",
  jwe: "eyJhbGciOiJkaXIiLCJlbmMiOiJBMjU2R0NNIiwidHlwIjoiSldUIn0..dq1kGUMFLY0DhDZG.Xk8dsRL3dIjqdNzDDEAQTyLD0ZZ7AYjxUwy_JljRcRksr9_4CdgNDcjiNyQcq3GadxXAO-LyVELIOu1QECg-T2lJFdEEs-oRp07GwD0.Oqd6deJEp2HFTxBjKCP-UA",
  sealed: "rLAY_8xlb4eBTOaIK0TOU4Hs3U8mND8EYV8PKqtrO_NnhohEWpTComnFmhPxfoCcMj1fNRbumz4",
  csrf: "tJy2pdgSm8tfeLAbz21PkrQUHNBCYbG7EpxfutVxWzs|71f959e667e4ec9451d495170ab7d3b09d0a6d7de542044f386719b4d43bfd3c",
  hotp: ["755224", "287082", "162583", "746508"],
  hotp256: "89744399",
  hotp512: "59407012",
  backup: "FbuChfVMOAdu$218c96e515cb0284a22bb615dd41b0a14de21ed57ed41c4361bb95d0c7ea7648",
  data: "676f6c64656e20776562617574686e207369676e65642064617461",
  es: { cose: "a5010203262001215820fe293c35cb1657524dcd2dd6f085c21ae84d3ac3c60e017d193a9e3e110b47e12258200b3957ed0aa7421f5ba692121e28bb828fba4a266f9b2da10360a07550238b61", sig: "30450220044d786e1cae198438f745428f421663a8fef265bd9d7665be93c190b2d13a28022100ce5ab5260c61772e456f63bb16625e066b9a6fe6358ac10780fef7b98c95a306", highSSig: "304502203763cbf43a058640e41480a7e9d111c6cfc5a88a4982f460d54443d219e4e47b022100a48249e4f0423e24e430047a7549903115b1683af598bfed26b9d0d312867019" },
  ed: { cose: "a401010327200621582081b4d07142a1ac8cc0db7c4c3dea1c2e763b516d101533503f7bd31c6cbf392c", sig: "88973c8d58398161c5d67b20d4d363ea189a76c1c2ac1e689ccf297412ff0b5414a680757ed701d82ef39afa36d745a78bcab8136c5c3a92769c8eaf600d0a0e" },
  rsa: { cose: "a401030339010020590100a72a0b03d9f292f99030d8b07c7065b1ce23ea3fca69ad7b1590511d4b162a158fd4e522f037df1d925005243d2b8b1bf760043447fea78d5484c61ee2f8c8c14a1a974f35b29e1c275312e63d3112af35ece2c44e597786d5d86cec075c9c1830beed102c5bd6850f7e0437a7e7778059cfe6cbba0925c009f6faf6dc76b828732ef6dd84ea14df34ccbcaf4f3e5294b8cbf9f525302db7e0f41fa1b68c08772f2150f640ca03c8041f7364a4c88a1adbddf064d5d05609b95ae7bfd1990e9c43f6e0d98537cc05530c9ca7b6f4c4fa835249948364d0f4679c544c4f5329e64a8f1d720ffc105575a3a22fb8b4494ecf27bb2e376e72a277732bf92e65eed72143010001", sig: "9448ae1a507ea7c9772e5fa703940a30e5097dc8bf5f25e214f9bca8dd667913f56aa37084b507810c122d17fd3b7e9766ffeb3c28a10e56843847f0dc0d236a3341c1251507750d6d4e58002a540cb3ab86916ead70f56c1e32b5818e3d72fcd4ca585c2b2a1e6272446dec88e3ad2e6b60eaf13fc206ad9671c47c95930ba1a337aeb2ace7f4bca88d5b70778006e89cc08f6c9286010185e06aa3c4886c9236cf0cdb832c2800edbd1b315cafffab7aab99d0e35c1fddf2d32933b2d83693897266d23ac222e84eefce3746a7028abb013704650a9926fc0e646b2f08d0d93b3319a4259fa4274cca1671ff42f8f45f9c5f01a1e0235fc986ad0ed511a5f6" },
  apple: { pem: "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgOsi6JYZdPhntxeBY\n5YtOVU2pJTi2E+WoZXErtcgXTXGhRANCAASBF3zvuAd3f5gUtWCpOV2HKVbhNV82\nCYetDHlikV2P30WlvVzd2Vg/oFzcpujlTw/qFi+yJVUX3HSiIZnEysPH\n-----END PRIVATE KEY-----\n", secret: "eyJhbGciOiJFUzI1NiIsImtpZCI6IktFWSIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJURUFNIiwiaWF0IjoxNzAwMDAwMDAwLCJleHAiOjE3MTU3NzcwMDAsImF1ZCI6Imh0dHBzOi8vYXBwbGVpZC5hcHBsZS5jb20iLCJzdWIiOiJjbGllbnQifQ.gsI1WIYRQ6NBDTsAmoZ5SvDl81sMsshyWFpmMBuDlpob2vbnarOrFYphqUF5E73-Rtyxo2fgveuUtpESd2DUKQ" },
};

const suites = {
  noble: createCryptoSuite(),
  node: createCryptoSuite([node()]),
  webcrypto: createCryptoSuite([webcrypto()]),
};

describe.each(Object.entries(suites))("golden vectors (%s)", (_name, suite) => {
  it("derives the same key, hashes and hmac", async () => {
    expect(hex(await deriveKey(suite, G.secret, "session"))).toBe(G.deriveKey);
    expect(await sha256Hex(suite, "hello golden")).toBe(G.sha256Hex);
    expect(hex(await sha256Bytes(suite, utf8("hello golden")))).toBe(G.sha256Hex);
    expect(hex(await hmacSha256(suite, "key", "data"))).toBe(G.hmac);
  });

  it("decodes a session JWE produced by the old code", async () => {
    const claims = await decodeToken({ crypto: suite, token: G.jwe, secret: G.secret, salt: "authjs.session-token", now: 1_700_000_100_000 });
    expect(claims).toEqual({ sub: "u1", name: "Ada", jti: "fixed-jti", iat: 1_700_000_000, exp: 1_700_003_600 });
    expect(await decodeToken({ crypto: suite, token: G.jwe, secret: G.secret, salt: "authjs.session-token", now: 1_700_009_000_000 })).toBeNull();
    expect(await decodeToken({ crypto: suite, token: G.jwe, secret: "other-secret", salt: "authjs.session-token", now: 1_700_000_100_000 })).toBeNull();
  });

  it("encodes a JWE that independent AES-256-GCM decrypts", async () => {
    const token = await encodeToken({ crypto: suite, token: { sub: "u2", jti: "j" }, secret: G.secret, salt: "s", maxAge: 60, now: 1_700_000_000_000 });
    const [header, empty, iv, ct, tag] = token.split(".") as [string, string, string, string, string];
    // The old header plus the key id added after the fixture was captured.
    expect(JSON.parse(Buffer.from(header, "base64url").toString())).toEqual({ ...JSON.parse(Buffer.from(G.jwe.split(".")[0]!, "base64url").toString()), kid: await keyId(suite, G.secret) });
    expect(empty).toBe("");
    expect(b64urlDecode(iv)).toHaveLength(12);
    expect(b64urlDecode(tag)).toHaveLength(16);
    const decipher = createDecipheriv("aes-256-gcm", await deriveKey(suite, G.secret, "s"), b64urlDecode(iv));
    decipher.setAAD(utf8(header));
    decipher.setAuthTag(b64urlDecode(tag));
    const plain = Buffer.concat([decipher.update(b64urlDecode(ct)), decipher.final()]).toString();
    expect(JSON.parse(plain)).toEqual({ sub: "u2", jti: "j", iat: 1_700_000_000, exp: 1_700_000_060 });
  });

  it("opens a sealed string produced by the old code", async () => {
    expect(await unsealString(suite, G.sealed, G.secret, "twofactor")).toBe("totp-secret-JBSWY3DPEHPK3PXP");
    expect(await unsealString(suite, G.sealed, G.secret, "other")).toBeNull();
    const again = await sealString(suite, "round trip", G.secret, "twofactor");
    expect(again).toMatch(/^k1\.[\w-]{8}\.[\w-]+$/);
    expect(await unsealString(suite, again, G.secret, "twofactor")).toBe("round trip");
  });

  it("verifies a CSRF cookie produced by the old code", async () => {
    const token = G.csrf.split("|")[0]!;
    expect(await verifyCsrfCookie(suite, G.csrf, G.secret)).toEqual({ token, valid: true });
    expect((await verifyCsrfCookie(suite, G.csrf, "other"))?.valid).toBe(false);
    const fresh = await createCsrfToken(suite, G.secret);
    expect(fresh.cookieValue.split("|")[1]).toBe(await sha256Hex(suite, `${fresh.token}${G.secret}`));
  });

  it("matches hotp codes and a stored backup code", async () => {
    const key = utf8("12345678901234567890");
    expect(await Promise.all([0, 1, 7, 123456].map((n) => hotp(suite, key, n, { digits: 6, algorithm: "SHA1" })))).toEqual(G.hotp);
    expect(await hotp(suite, utf8("12345678901234567890123456789012"), 5, { digits: 8, algorithm: "SHA256" })).toBe(G.hotp256);
    expect(await hotp(suite, utf8("1234567890123456789012345678901234567890123456789012345678901234"), 5, { digits: 8, algorithm: "SHA512" })).toBe(G.hotp512);
    expect(await consumeBackupCode(suite, "abcde fghjk", [G.backup])).toEqual([]);
    expect(await consumeBackupCode(suite, "ABCDE-FGHJL", [G.backup])).toBeNull();
    expect((await hashBackupCode(suite, "ABCDE-FGHJK")).includes("$")).toBe(true);
  });

  it("verifies the old ES256, high-S ES256, EdDSA and RS256 signatures", async () => {
    const data = fromHex(G.data);
    const flip = (sig: string) => fromHex(sig.slice(0, -2) + (sig.endsWith("00") ? "01" : "00"));
    expect(await verifySignature(suite, fromHex(G.es.cose), data, fromHex(G.es.sig))).toBe(true);
    expect(await verifySignature(suite, fromHex(G.es.cose), data, fromHex(G.es.highSSig))).toBe(true);
    expect(await verifySignature(suite, fromHex(G.es.cose), data, flip(G.es.sig))).toBe(false);
    expect(await verifySignature(suite, fromHex(G.es.cose), utf8("tampered"), fromHex(G.es.sig))).toBe(false);
    expect(await verifySignature(suite, fromHex(G.ed.cose), data, fromHex(G.ed.sig))).toBe(true);
    expect(await verifySignature(suite, fromHex(G.ed.cose), utf8("tampered"), fromHex(G.ed.sig))).toBe(false);
    expect(await verifySignature(suite, fromHex(G.rsa.cose), data, fromHex(G.rsa.sig))).toBe(true);
    expect(await verifySignature(suite, fromHex(G.rsa.cose), utf8("tampered"), fromHex(G.rsa.sig))).toBe(false);
  });
});

describe("golden vectors (noble only)", () => {
  it("signs the Apple client secret byte for byte", () => {
    expect(appleClientSecret({ teamId: "TEAM", keyId: "KEY", clientId: "client", privateKey: G.apple.pem, now: 1_700_000_000_000 })).toBe(G.apple.secret);
  });
});
