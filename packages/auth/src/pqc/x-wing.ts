import { ml_kem768_x25519 } from "@noble/post-quantum/hybrid.js";
import type { CryptoProvider, Kem } from "../crypto/types.js";
import { expectLength, randomSeed } from "./util.js";

const SEED = 32;
const PUBLIC_KEY = 1216;
const CIPHERTEXT = 1120;

function make(): Kem {
  const kem = ml_kem768_x25519;
  return {
    publicKeyLength: PUBLIC_KEY,
    ciphertextLength: CIPHERTEXT,
    seedLength: SEED,
    generateKey(seed) {
      const privateKey = seed ? Uint8Array.from(seed) : randomSeed(SEED);
      expectLength("seed", privateKey, SEED);
      return { privateKey, publicKey: kem.keygen(privateKey).publicKey };
    },
    encapsulate(publicKey) {
      expectLength("public key", publicKey, PUBLIC_KEY);
      const { cipherText, sharedSecret } = kem.encapsulate(publicKey);
      return { sharedSecret, ciphertext: cipherText };
    },
    decapsulate(privateKey, ciphertext) {
      expectLength("seed", privateKey, SEED);
      expectLength("ciphertext", ciphertext, CIPHERTEXT);
      // The X-Wing secret key is the seed itself.
      return kem.decapsulate(ciphertext, privateKey);
    },
  };
}

/** Pure-JS X-Wing (ML-KEM-768 + X25519 hybrid KEM). */
export function xWing(): CryptoProvider {
  let kem: Kem | undefined;
  return {
    name: "x-wing",
    kem: (alg) => (alg === "X-Wing" ? (kem ??= make()) : undefined),
  };
}
