import { describe, expect, it } from "vitest";
import { b64urlDecode, b64urlEncode } from "./bytes";
import { createCryptoSuite } from "./crypto/suite";
import { node } from "./crypto/node";
import { webcrypto } from "./crypto/webcrypto";
import type { KemAlg } from "./crypto/types";
import { AuthError } from "./errors";
import { pqc } from "./pqc/index";
import { generateKemKey, openSealed, openSealedString, sealTo } from "./seal";

const PQC = [pqc()];
const ALGS: KemAlg[] = ["ML-KEM-768", "ML-KEM-1024", "X-Wing"];
const ML_KEM: KemAlg[] = ["ML-KEM-768", "ML-KEM-1024"];

/** Replaces one base64url character in the middle of a part, so the decoded bytes always change. */
function tamper(value: string, part: number): string {
  const parts = value.split(".");
  const p = parts[part]!;
  const i = Math.floor(p.length / 2);
  parts[part] = p.slice(0, i) + (p[i] === "A" ? "B" : "A") + p.slice(i + 1);
  return parts.join(".");
}

describe("sealTo", () => {
  it.each(ALGS)("round trips with %s", async (alg) => {
    const key = await generateKemKey(alg, { crypto: PQC });
    expect(key.alg).toBe(alg);
    const sealed = await sealTo(key, "hello", { crypto: PQC });
    expect(sealed.startsWith(`kx1.${alg}.`)).toBe(true);
    expect(sealed.split(".")).toHaveLength(4);
    expect(await openSealedString(key, sealed, { crypto: PQC })).toBe("hello");
    expect(new TextDecoder().decode((await openSealed(key, sealed, { crypto: PQC }))!)).toBe("hello");
  });

  it.each(ALGS)("has a fixed envelope size for a 100 byte plaintext with %s", async (alg) => {
    const key = await generateKemKey(alg, { crypto: PQC });
    const sealed = await sealTo(key, new Uint8Array(100), { crypto: PQC });
    const ctLength = { "ML-KEM-768": 1088, "ML-KEM-1024": 1568, "X-Wing": 1120 }[alg];
    const b64 = (n: number) => Math.ceil((n * 4) / 3);
    expect(sealed).toHaveLength(`kx1.${alg}.`.length + b64(ctLength) + 1 + b64(100 + 16));
  });

  it.each(ML_KEM)("opens across providers with %s", async (alg) => {
    const natives = [node(), webcrypto()].filter((p) => p.kem?.(alg));
    for (const native of natives) {
      const viaPqc = await generateKemKey(alg, { crypto: PQC });
      expect(await openSealedString(viaPqc, await sealTo(viaPqc, "x1", { crypto: [native] }), { crypto: PQC })).toBe("x1");
      const viaNative = await generateKemKey(alg, { crypto: [native] });
      const sealed = await sealTo(viaNative, "x2", { crypto: PQC });
      expect(await openSealedString(viaNative, sealed, { crypto: [native] })).toBe("x2");
      expect(await openSealedString(viaNative, await sealTo(viaNative, "x3", { crypto: [native] }), { crypto: PQC })).toBe("x3");
    }
  });

  it("returns null for a wrong key", async () => {
    const a = await generateKemKey("X-Wing", { crypto: PQC });
    const b = await generateKemKey("X-Wing", { crypto: PQC });
    expect(await openSealedString(b, await sealTo(a, "secret", { crypto: PQC }), { crypto: PQC })).toBeNull();
  });

  it("binds the context", async () => {
    const key = await generateKemKey("ML-KEM-768", { crypto: PQC });
    const sealed = await sealTo(key, "secret", { crypto: PQC, context: "a" });
    expect(await openSealedString(key, sealed, { crypto: PQC, context: "a" })).toBe("secret");
    expect(await openSealedString(key, sealed, { crypto: PQC, context: "b" })).toBeNull();
    expect(await openSealedString(key, sealed, { crypto: PQC })).toBeNull();
  });

  it("rejects a tampered part", async () => {
    const key = await generateKemKey("ML-KEM-768", { crypto: PQC });
    const sealed = await sealTo(key, "secret", { crypto: PQC });
    expect(await openSealedString(key, sealed, { crypto: PQC })).toBe("secret");
    for (const part of [1, 2, 3]) expect(await openSealedString(key, tamper(sealed, part), { crypto: PQC })).toBeNull();
    expect(await openSealedString(key, sealed.replace("kx1.", "kx2."), { crypto: PQC })).toBeNull();
  });

  it("rejects a swapped algorithm", async () => {
    const small = await generateKemKey("ML-KEM-768", { crypto: PQC });
    const big = await generateKemKey("ML-KEM-1024", { crypto: PQC });
    const sealed = await sealTo(small, "secret", { crypto: PQC });
    expect(await openSealedString(big, sealed, { crypto: PQC })).toBeNull();
    expect(await openSealedString(big, sealed.replace("ML-KEM-768", "ML-KEM-1024"), { crypto: PQC })).toBeNull();
    expect(await openSealedString(small, sealed.replace("ML-KEM-768", "ML-KEM-1024"), { crypto: PQC })).toBeNull();
    expect(await openSealedString(small, sealed.replace("ML-KEM-768", "ML-KEM-512"), { crypto: PQC })).toBeNull();
  });

  it("returns null for truncated and malformed input", async () => {
    const key = await generateKemKey("X-Wing", { crypto: PQC });
    const sealed = await sealTo(key, "secret", { crypto: PQC });
    const parts = sealed.split(".");
    for (const bad of [
      "",
      "kx1",
      "kx1.X-Wing",
      parts.slice(0, 3).join("."),
      `${sealed}.extra`,
      sealed.slice(0, -10),
      `${parts[0]}.${parts[1]}.${parts[2]!.slice(0, 100)}.${parts[3]}`,
      `${parts[0]}.${parts[1]}.${parts[2]}.${parts[3]!.slice(0, 10)}`,
      `${parts[0]}.${parts[1]}.${parts[2]}.`,
      `${parts[0]}.${parts[1]}.!!!.${parts[3]}`,
    ]) {
      expect(await openSealedString(key, bad, { crypto: PQC })).toBeNull();
    }
    expect(await openSealedString(key, 42 as unknown as string, { crypto: PQC })).toBeNull();
  });

  it("returns null for oversized input", async () => {
    const key = await generateKemKey("X-Wing", { crypto: PQC });
    const sealed = await sealTo(key, "secret", { crypto: PQC });
    expect(await openSealedString(key, `${sealed}${"A".repeat(1024 * 1024)}`, { crypto: PQC })).toBeNull();
  });

  it("throws for malformed keys", async () => {
    const key = await generateKemKey("ML-KEM-768", { crypto: PQC });
    const short = { alg: "ML-KEM-768" as const, publicKey: b64urlEncode(b64urlDecode(key.publicKey).subarray(1)) };
    await expect(sealTo(short, "x", { crypto: PQC })).rejects.toThrow(/public key must be 1184 bytes/);
    await expect(sealTo({ alg: "ML-KEM-768", publicKey: "!!!" }, "x", { crypto: PQC })).rejects.toThrow(/public key/);
    await expect(sealTo({ alg: "ML-KEM-512" as any, publicKey: key.publicKey }, "x", { crypto: PQC })).rejects.toThrow(/unknown sealing algorithm/);
    const sealed = await sealTo(key, "x", { crypto: PQC });
    await expect(openSealed({ alg: "ML-KEM-768", privateKey: b64urlEncode(new Uint8Array(32)) }, sealed, { crypto: PQC })).rejects.toThrow(/private key must be 64 bytes/);
    const xw = await generateKemKey("X-Wing", { crypto: PQC });
    await expect(openSealed({ alg: "X-Wing", privateKey: key.privateKey }, sealed, { crypto: PQC })).rejects.toThrow(/private key must be 32 bytes/);
    expect(xw.privateKey).toBeTruthy();
  });

  it("seals binary, unicode and empty plaintext", async () => {
    const key = await generateKemKey("X-Wing", { crypto: PQC });
    const binary = Uint8Array.from({ length: 256 }, (_, i) => i);
    expect(await openSealed(key, await sealTo(key, binary, { crypto: PQC }), { crypto: PQC })).toEqual(binary);
    const text = "café 日本語 🚀";
    expect(await openSealedString(key, await sealTo(key, text, { crypto: PQC }), { crypto: PQC })).toBe(text);
    expect(await openSealedString(key, await sealTo(key, "", { crypto: PQC }), { crypto: PQC })).toBe("");
    expect(await openSealed(key, await sealTo(key, new Uint8Array(0), { crypto: PQC }), { crypto: PQC })).toHaveLength(0);
  });

  it("produces a different envelope for every seal", async () => {
    const key = await generateKemKey("ML-KEM-768", { crypto: PQC });
    const a = await sealTo(key, "same", { crypto: PQC });
    const b = await sealTo(key, "same", { crypto: PQC });
    expect(a).not.toBe(b);
  });

  it("names the import when no provider supplies the algorithm", async () => {
    const key = await generateKemKey("X-Wing", { crypto: PQC });
    for (const run of [() => generateKemKey("X-Wing"), () => sealTo(key, "x"), () => openSealed({ alg: "X-Wing", privateKey: key.privateKey }, "kx1.X-Wing.a.b")]) {
      const error = await run().catch((e: unknown) => e);
      expect(error).toBeInstanceOf(AuthError);
      expect((error as AuthError).code).toBe("UnsupportedAlgorithm");
      expect((error as AuthError).message).toContain("X-Wing");
      expect((error as AuthError).message).toContain("@krate/auth/pqc");
    }
    expect(createCryptoSuite().supports("kem", "X-Wing")).toBe(false);
  });
});
