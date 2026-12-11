import { b64urlEncode } from "../bytes.js";
import { createCryptoSuite } from "../crypto/suite.js";
import { AuthError } from "../errors.js";
import { decorate, isTokenAlg, publicJwkOf, thumbprint } from "./jwk.js";
import type { GenerateSigningKeyOptions, SigningKeyPair, TokenAlg } from "./types.js";

/**
 * A new signing key as a private and a public JWK. Store the private one in
 * AUTH_SIGNING_KEYS (inside a JWK Set or array) and publish the public one, which
 * `GET {basePath}/jwks` does for you.
 */
export async function generateSigningKey(alg: TokenAlg, options: GenerateSigningKeyOptions = {}): Promise<SigningKeyPair> {
  if (!isTokenAlg(alg)) throw new AuthError("Configuration", `generateSigningKey supports EdDSA, ES256 and ML-DSA-44/65/87, not ${JSON.stringify(String(alg).slice(0, 32))}`, 500);
  const suite = createCryptoSuite(options.crypto ?? []);
  const scheme = suite.signature(alg);
  const pair = await scheme.generateKey!();
  const base = publicJwkOf(alg, pair.publicKey);
  const kid = options.kid ?? (await thumbprint(suite, base));
  const publicJwk = decorate(base, kid, alg);
  const privateJwk = { ...publicJwk, [alg.startsWith("ML-DSA") ? "priv" : "d"]: b64urlEncode(pair.privateKey) };
  return { privateJwk, publicJwk };
}
