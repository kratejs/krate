import { createCryptoSuite } from "../crypto/suite.js";
import type { CryptoProvider } from "../crypto/types.js";
import { thumbprint } from "./jwk.js";
import type { JsonWebKeyLike } from "./types.js";

export { generateSigningKey } from "./generate.js";
export { createTokenVerifier } from "./verifier.js";
export type {
  GenerateSigningKeyOptions,
  IssueTokenParams,
  JsonWebKeyLike,
  JwkSet,
  JwksOptions,
  SigningKeyPair,
  TokenAlg,
  TokenClaims,
  TokenOptions,
  TokenVerifierOptions,
  VerifyTokenOptions,
} from "./types.js";

/** The RFC 7638 thumbprint (SHA-256, base64url) of an OKP, EC, AKP or RSA key. Only the public members are read. */
export function jwkThumbprint(jwk: JsonWebKeyLike, options: { crypto?: CryptoProvider[] } = {}): Promise<string> {
  return thumbprint(createCryptoSuite(options.crypto ?? []), jwk);
}
