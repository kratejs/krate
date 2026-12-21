import { ml_dsa44, ml_dsa65, ml_dsa87 } from "@noble/post-quantum/ml-dsa.js";
import { b64urlEncode } from "../bytes.js";
import type { CryptoProvider, SignatureAlg, SignatureScheme } from "../crypto/types.js";
import { accelerated, replyBoolean, replyBytes } from "./native.js";
import { expectLength, randomSeed, seedCache } from "./util.js";

const SEED = 32;

const LEVELS = {
  "ML-DSA-44": ml_dsa44,
  "ML-DSA-65": ml_dsa65,
  "ML-DSA-87": ml_dsa87,
} as const;

function scheme(alg: keyof typeof LEVELS): SignatureScheme {
  const dsa = LEVELS[alg];
  const expanded = seedCache<Uint8Array>();
  const secretOf = (seed: Uint8Array): Uint8Array => {
    expectLength("seed", seed, SEED);
    return expanded(seed, () => dsa.keygen(seed).secretKey);
  };
  return {
    generateKey(seed) {
      const privateKey = seed ? Uint8Array.from(seed) : randomSeed(SEED);
      expectLength("seed", privateKey, SEED);
      return { privateKey, publicKey: dsa.keygen(privateKey).publicKey };
    },
    // Hedged signing with an empty context, as RFC 9964 specifies for WebAuthn.
    sign(privateKey, message) {
      expectLength("seed", privateKey, SEED);
      return accelerated(
        () => ({ op: "sign", alg, privateKey: b64urlEncode(privateKey), message: b64urlEncode(message) }),
        (r) => replyBytes(r.signature, dsa.lengths.signature),
        () => dsa.sign(message, secretOf(privateKey)),
      );
    },
    verify(publicKey, message, signature) {
      if (publicKey.length !== dsa.lengths.publicKey || signature.length !== dsa.lengths.signature) return false;
      return accelerated(
        () => ({ op: "verify", alg, publicKey: b64urlEncode(publicKey), message: b64urlEncode(message), signature: b64urlEncode(signature) }),
        (r) => replyBoolean(r.valid),
        () => {
          try {
            return dsa.verify(signature, message, publicKey);
          } catch {
            return false;
          }
        },
      );
    },
  };
}

/** ML-DSA-44/65/87 (FIPS 204) in pure JS, for runtimes without native support. Native under the Krate server. */
export function mlDsa(): CryptoProvider {
  const cache = new Map<SignatureAlg, SignatureScheme>();
  return {
    name: "ml-dsa",
    signature(alg) {
      if (!(alg in LEVELS)) return undefined;
      let s = cache.get(alg);
      if (!s) cache.set(alg, (s = scheme(alg as keyof typeof LEVELS)));
      return s;
    },
  };
}
