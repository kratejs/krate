import type { CryptoProvider } from "../crypto/types.js";
import { mlDsa } from "./ml-dsa.js";
import { mlKem } from "./ml-kem.js";
import { xWing } from "./x-wing.js";

export { mlDsa, mlKem, xWing };

/** Every pure-JS post-quantum algorithm: ML-DSA, ML-KEM and X-Wing. */
export function pqc(): CryptoProvider {
  const parts = [mlDsa(), mlKem(), xWing()];
  return {
    name: "pqc",
    signature: (alg) => parts.map((p) => p.signature?.(alg)).find((s) => s !== undefined),
    kem: (alg) => parts.map((p) => p.kem?.(alg)).find((k) => k !== undefined),
  };
}
