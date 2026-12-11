import { createCryptoSuite } from "../crypto/suite.js";
import type { CryptoSuite } from "../crypto/types.js";
import { AuthError } from "../errors.js";
import { numberOption } from "./numbers.js";
import { isTokenAlg, readJwk, thumbprint } from "./jwk.js";
import type { TokenClaims, TokenVerifierOptions } from "./types.js";
import { checkClaims, parseJws, selectKeys, verifySignature, type VerifyKey } from "./verify.js";

const COOLDOWN_MS = 30_000;
const FETCH_TIMEOUT_MS = 5_000;
const MAX_SET_BYTES = 1024 * 1024;
const MAX_SET_KEYS = 100;
const LOCAL_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

function config(message: string): AuthError {
  return new AuthError("Configuration", `createTokenVerifier: ${message}`, 500);
}

function optionNumber(value: unknown, fallback: number, name: string): number {
  try {
    return numberOption(value, fallback, name);
  } catch (err) {
    if (err instanceof AuthError) throw config(`\`${name}\` must be a finite number of 0 or more`);
    throw err;
  }
}

function checkUrl(value: string): URL {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw config("`jwks` is a string, so it must be a URL");
  }
  if (url.protocol !== "https:" && !(url.protocol === "http:" && LOCAL_HOSTS.has(url.hostname))) {
    throw config("the JWKS URL must use https (http is only accepted for localhost)");
  }
  return url;
}

/** The keys of a set that this verifier understands and allows; everything else is skipped. */
async function usableKeys(set: unknown, suite: CryptoSuite, allowed: ReadonlySet<string>): Promise<VerifyKey[] | null> {
  const list = set !== null && typeof set === "object" ? (set as { keys?: unknown }).keys : undefined;
  if (!Array.isArray(list)) return null;
  const out: VerifyKey[] = [];
  for (const entry of list.slice(0, MAX_SET_KEYS)) {
    try {
      const parsed = await readJwk(entry, suite, { allowRsa: true });
      if (!allowed.has(parsed.alg) || !suite.supports("signature", parsed.alg)) continue;
      out.push({ kid: parsed.kid ?? (await thumbprint(suite, parsed.publicJwk)), alg: parsed.alg, publicKey: parsed.publicKey });
    } catch {
      // a key this verifier does not understand must not fail the whole set
    }
  }
  return out;
}

/** Reads the body as text, aborting once it passes the cap; content-length is not trusted. */
async function readCapped(res: Response): Promise<string> {
  const tooLarge = () => new Error("JWKS response is too large");
  if (!res.body) {
    const text = await res.text();
    if (text.length > MAX_SET_BYTES) throw tooLarge();
    return text;
  }
  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > MAX_SET_BYTES) {
      await reader.cancel().catch(() => {});
      throw tooLarge();
    }
    chunks.push(value);
  }
  const all = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    all.set(chunk, at);
    at += chunk.byteLength;
  }
  return new TextDecoder().decode(all);
}

async function fetchSet(url: URL, fetchImpl: typeof fetch): Promise<unknown> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS);
  try {
    const res = await fetchImpl(url.href, { signal: controller.signal, redirect: "error", headers: { accept: "application/jwk-set+json, application/json" } });
    if (!res.ok) throw new Error(`JWKS request failed with ${res.status}`);
    return JSON.parse(await readCapped(res));
  } finally {
    clearTimeout(timer);
  }
}

/**
 * A verifier for services that only check tokens. `algorithms` is the allowlist: a
 * token whose `alg` is not listed, or whose key is of another algorithm, is rejected.
 * It resolves to the claims, or null for any invalid token.
 */
export function createTokenVerifier(options: TokenVerifierOptions): (token: string) => Promise<TokenClaims | null> {
  const algorithms = options.algorithms;
  if (!Array.isArray(algorithms) || algorithms.length === 0) throw config("`algorithms` is required: list the algorithms you accept, for example [\"EdDSA\"]");
  for (const alg of algorithms) {
    if (alg !== "RS256" && !isTokenAlg(alg)) throw config(`unsupported algorithm ${JSON.stringify(String(alg).slice(0, 32))}; use EdDSA, ES256, ML-DSA-44/65/87 or RS256`);
  }
  const allowed = new Set<string>(algorithms);
  const suite = createCryptoSuite(options.crypto ?? []);
  // Fail now, not on the first token, when an allowed algorithm has no provider.
  for (const alg of algorithms) if (!suite.supports("signature", alg)) suite.signature(alg);
  const tolerance = optionNumber(options.clockTolerance, 5, "clockTolerance");
  const ttl = optionNumber(options.cacheTtl, 300, "cacheTtl") * 1000;
  const staleLimit = ttl + optionNumber(options.maxStale, 3600, "maxStale") * 1000;

  const source = options.jwks;
  const url = typeof source === "string" ? checkUrl(source) : undefined;
  const load: () => Promise<unknown> = url
    ? () => {
        const impl = options.fetch ?? globalThis.fetch;
        if (typeof impl !== "function") throw config("no fetch is available; pass `fetch`");
        return fetchSet(url, impl);
      }
    : typeof source === "function"
      ? () => source()
      : () => Promise.resolve(source);
  const remote = url !== undefined || typeof source === "function";

  let keys: VerifyKey[] | undefined;
  let fetchedAt = 0;
  let lastAttempt = -Infinity;
  let inflight: Promise<void> | undefined;

  function refresh(): Promise<void> {
    if (inflight) return inflight;
    lastAttempt = Date.now();
    const run = async () => {
      try {
        const parsed = await usableKeys(await load(), suite, allowed);
        if (parsed) {
          keys = parsed;
          fetchedAt = Date.now();
        }
      } catch {
        // keep serving the last good set
      }
    };
    inflight = run().finally(() => {
      inflight = undefined;
    });
    return inflight;
  }

  async function currentKeys(unknownKid: boolean): Promise<VerifyKey[]> {
    if (!remote) return (keys ??= (await usableKeys(source, suite, allowed)) ?? []);
    const now = Date.now();
    const due = keys === undefined || now - fetchedAt >= ttl || unknownKid;
    if (due && (inflight || now - lastAttempt >= COOLDOWN_MS)) await refresh();
    // Refreshes keep failing: stop trusting a set that is too old.
    if (keys && Date.now() - fetchedAt >= staleLimit) return [];
    return keys ?? [];
  }

  return async (token) => {
    try {
      const jws = parseJws(token, allowed);
      if (!jws) return null;
      let set = await currentKeys(false);
      let candidates = selectKeys(set, jws);
      if (candidates.length === 0 && remote && jws.kid !== undefined && !set.some((k) => k.kid === jws.kid)) {
        set = await currentKeys(true);
        candidates = selectKeys(set, jws);
      }
      if (candidates.length === 0 || !(await verifySignature(suite, jws, candidates))) return null;
      return checkClaims(jws.payload, { issuer: options.issuer, audience: options.audience, clockTolerance: tolerance });
    } catch {
      return null;
    }
  };
}

