import { ml_kem1024, ml_kem768 } from "@noble/post-quantum/ml-kem.js";
import type { CryptoProvider, Kem, KemAlg } from "../crypto/types.js";
import { expectLength, randomSeed, seedCache } from "./util.js";

const LEVELS = {
  "ML-KEM-768": ml_kem768,
  "ML-KEM-1024": ml_kem1024,
} as const;

function make(alg: keyof typeof LEVELS): Kem {
  const kem = LEVELS[alg];
  const { seed: seedLength, publicKey: publicKeyLength, cipherText: ciphertextLength } = kem.lengths;
  const expanded = seedCache<Uint8Array>();
  return {
    publicKeyLength: publicKeyLength!,
    ciphertextLength: ciphertextLength!,
    seedLength: seedLength!,
    generateKey(seed) {
      const privateKey = seed ? Uint8Array.from(seed) : randomSeed(seedLength!);
      expectLength("seed", privateKey, seedLength!);
      return { privateKey, publicKey: kem.keygen(privateKey).publicKey };
    },
    encapsulate(publicKey) {
      expectLength("public key", publicKey, publicKeyLength!);
      const { cipherText, sharedSecret } = kem.encapsulate(publicKey);
      return { sharedSecret, ciphertext: cipherText };
    },
    decapsulate(privateKey, ciphertext) {
      expectLength("seed", privateKey, seedLength!);
      expectLength("ciphertext", ciphertext, ciphertextLength!);
      return kem.decapsulate(ciphertext, expanded(privateKey, () => kem.keygen(privateKey).secretKey));
    },
  };
}

/** Pure-JS ML-KEM-768 and ML-KEM-1024 (FIPS 203). */
export function mlKem(): CryptoProvider {
  const cache = new Map<KemAlg, Kem>();
  return {
    name: "ml-kem",
    kem(alg) {
      if (!(alg in LEVELS)) return undefined;
      let k = cache.get(alg);
      if (!k) cache.set(alg, (k = make(alg as keyof typeof LEVELS)));
      return k;
    },
  };
}
