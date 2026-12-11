# @krate/auth: pluggable cryptography and opt-in post-quantum support

Research for a major `@krate/auth` change. Written 2026-12-07 against `dev` at
`e85ef522`.

Status: implemented the same day on branch `feat/auth-pluggable-crypto`. Decisions
taken, and where the implementation departs from the text below:

- The token issuer with JWKS is in scope and built.
- Signing keys are explicit (`tokens.keys`, `AUTH_SIGNING_KEYS`) or external
  (KMS). Nothing is derived from `AUTH_SECRET`, so section 6.3's derived-key
  default does not apply.
- ML-KEM-512 is not offered.
- The core stays on noble v1. The `pqc` entries bundle their own noble v2.
- There is no JWE form for ML-KEM, experimental or otherwise; only the private
  `kx1.` envelope.
- Native providers stay opt-in; the built-in pure-JS provider is the default.
- `passkeys.algorithms` and `accounts` live at the top level of the options, not
  under `crypto`.

## 1. Recommendation

Build it in this order. Each step is useful on its own.

1. **Put every primitive behind a `CryptoProvider`.** Today 4 modules import
   `@noble/*` directly and 19 call sites use sync helpers from `crypto.ts`. The
   interface has to be async, because WebCrypto and KMS backends are async.
   Output stays byte-identical, so this is a refactor with golden-vector tests.
2. **Ship three providers:** `noble()` (default, what runs today), `node()`
   (`node:crypto`) and `webcrypto()` (`crypto.subtle`). The native ones are the
   real payoff of pluggability: 6-20x faster PQ operations, no pure-JS
   side-channel exposure, and noble is 40% of the current bundle.
3. **Make the formats algorithm-agile:** config-side allowlists, `kid`, and a
   version prefix on sealed strings. Without this no later algorithm can be
   rolled out or rolled back safely.
4. **Add `@krate/auth/pqc` as an opt-in entry point** with ML-DSA-44/65/87,
   ML-KEM-768/1024 and X-Wing. It costs 11.3 KB gzipped and only for apps that
   import it.
5. **Wire ML-DSA into two places:** passkey verification (COSE -48/-49/-50) and
   a new signed-token issuer with a JWKS endpoint.
6. **Wire ML-KEM into one place:** a public-key sealing helper and at-rest
   envelope, defaulting to the X-Wing hybrid. Keep it marked experimental,
   because no JOSE identifier for ML-KEM is final.

Two findings shape the whole design:

- **Sessions are already quantum-resistant.** The session cookie, the OAuth
  check cookies and the sealed TOTP secrets are AES-256-GCM under an
  HKDF-SHA-256 key. NIST IR 8547 (final, October 2026) says it does not expect
  to transition away from these. Post-quantum work here means adding new
  asymmetric features, not replacing the session crypto.
- **ML-DSA does not fit in a session cookie.** A typical ML-DSA-65 JWS is 4745
  characters against a 3933-character cookie chunk. ML-DSA belongs in tokens
  sent as `Authorization` headers and in passkey verification, not in cookies.

## 2. What the package does today

| Use | Primitive | Where |
|---|---|---|
| Session JWT and OAuth state/PKCE/nonce cookies | JWE compact, `alg: dir`, `enc: A256GCM`, key from HKDF-SHA-256 over `AUTH_SECRET` | `packages/auth/src/crypto.ts:54` |
| TOTP secret at rest | AES-256-GCM, `iv \|\| ciphertext`, no version byte | `crypto.ts:99` |
| CSRF token, email token, passkey challenge hash | `SHA-256(token + secret)` | `crypto.ts:125`, `email-flow.ts:11`, `passkeys.ts:54` |
| TOTP codes | HMAC-SHA-1/256/512 | `totp.ts` |
| PKCE | SHA-256 | `oauth-flow.ts` |
| Passkey signature verification | ES256 (-7), EdDSA (-8), RS256 (-257, hand-written BigInt PKCS#1 v1.5) | `webauthn.ts:16`, `webauthn.ts:191` |
| Apple client secret | ES256 signing | `providers/apple-secret.ts:43` |
| Randomness | `globalThis.crypto.getRandomValues` | `bytes.ts:98` |

Other facts that matter for the design:

- `jwt.encode` / `jwt.decode` overrides already exist (`config.ts:136`). They are
  the only extension point, and they cover the session token only.
- Secret rotation is a list of strings; decode tries each (`crypto.ts:86`).
- The only algorithm check on decode is a hard-coded `dir` / `A256GCM` compare.
- Passkeys offer a fixed `SUPPORTED_ALGORITHMS = [-7, -8, -257]` and accept any
  of them at registration, regardless of what was offered.
- ID tokens are decoded without signature verification
  (`oauth-flow.ts:147`). That is allowed for tokens fetched directly from the
  token endpoint, and it means provider trust rests on TLS, which the runtime
  owns.
- OAuth `access_token`, `refresh_token` and `id_token` are stored as plain text
  columns (`adapters/drizzle/ddl.ts:39`).
- `credentialPublicKey` is `TEXT` in all three dialects, so a 1952-byte
  ML-DSA-65 key (about 2.7K characters as COSE base64url) fits without a
  migration.
- Bundle: `src/index.ts` minifies to 162.8 KB (55.5 KB gzip). Noble accounts
  for 64.6 KB of that: curves 41.3, hashes 14.4, ciphers 8.9.
- Sync public API that an async provider affects: `appleClientSecret()` and the
  `webauthn` build entry.

## 3. Where a quantum attacker changes anything

| Surface | Quantum exposure | Who controls the fix |
|---|---|---|
| Session and check cookies, sealed TOTP | None beyond Grover; AES-256 and SHA-256 remain acceptable | Already fine |
| `AUTH_SECRET` | Only if it has under 256 bits of entropy | App; add a startup warning |
| Passkeys | Forgery of ES256/EdDSA/RS256 assertions once a CRQC exists | Authenticator picks the key type; Krate must be able to verify ML-DSA |
| Apple client secret | ES256 | Apple |
| ID tokens, token endpoint | TLS key exchange and provider signatures | Runtime TLS stack and the provider |
| Tokens Krate issues to other services | Not offered today | Krate; this is where ML-DSA is a real feature |
| Data encrypted to a public key | Not offered today | Krate; this is where ML-KEM applies |

Harvest-now-decrypt-later applies to long-lived confidentiality. Auth tokens
are short-lived and their forgery risk is not retroactive, so there is no
urgency argument for sessions. The transition dates from IR 8547 are:
RSA, ECDSA, EdDSA and ECDH deprecated after 2030 and disallowed after 2035.

## 4. Ecosystem status

### Runtimes

| Runtime | ML-DSA | ML-KEM | Notes |
|---|---|---|---|
| Node.js | `node:crypto` from 24.6, `crypto.subtle` from 24.7 | both from 24.7 | Needs OpenSSL 3.5. WebCrypto side is "active development" and prints an `ExperimentalWarning` per algorithm (observed on 24.22.2); `node:crypto` does not |
| Deno | 2.8.2 | 2.8.2 | Reported via changelog mirrors, not Deno's own notes |
| Bun | yes | 768 and 1024 documented | `node:crypto` has no `encapsulate`/`decapsulate` (confirmed on 1.4.2) |
| Cloudflare Workers | 44/65/87 | 768/1024, no 512 | Behind the `webcrypto_modern_algorithms` compat flag |
| Chrome | origin trial 151-154 | origin trial | Not shipped; flag `webcrypto-pqc` |
| Firefox, Safari | none found | none found | |

Consequence: drop ML-KEM-512 from the supported set, since two runtimes omit
it. Feature-detect with `SubtleCrypto.supports()` and resolve the provider at
startup, never per request.

### Libraries

- `@noble/post-quantum` 0.7.1 (2026-08-27). Pure JS, sync. Not independently
  audited; the README makes no constant-time claim and notes that ML-DSA signing
  has secret-dependent early exits. It requires noble v2 (`hashes`, `curves`,
  `ciphers` 2.x), which is ESM-only, needs `.js` import suffixes and Node
  20.19+. The auth package is on v1.
- Because `scripts/build.mjs` bundles dependencies, a `pqc` entry can carry its
  own noble v2 SHA-3 without forcing the core onto v2. Migrating the core to v2
  is still the cleaner end state, and belongs in step 1.
- `jose` has supported ML-DSA with `AKP` keys since 6.1.0. SimpleWebAuthn
  14.0.0, go-webauthn 0.18.0 and webauthn4j 0.32.0 verify ML-DSA passkeys
  (secondary source).
- Go: `crypto/mlkem` and `crypto/hpke` are in 1.26, which `go.mod` targets.
  `crypto/mldsa` only arrives in 1.27, so a Go sidecar cannot verify ML-DSA
  tokens with the standard library until the toolchain moves.

### Standards

| Topic | Status | Use it? |
|---|---|---|
| ML-DSA in JOSE/COSE | RFC 9964, May 2026. `alg` `ML-DSA-44/65/87`, `kty` `AKP`, `priv` is the 32-byte seed, COSE -48/-49/-50, context must be empty | Yes, as specified |
| WebAuthn Level 3 | W3C Recommendation, 2026-08-25. Takes any registered COSE alg | Yes |
| Composite ML-DSA + classical in JOSE | Working group draft 07, IDs requested only | Not yet |
| ML-KEM in JOSE | `draft-ietf-cose-pqc-kem-01`, names marked "Recommended: No", may change | Experimental only |
| HPKE in JOSE | In the RFC Editor queue, no number | Watch |
| X-Wing | Individual draft 11; shipped in age 1.3 and the Chrome trial | Yes, for private formats |
| SLH-DSA in JOSE | Not an RFC, IANA review "Not OK" | No |

Adoption: 1Password creates ML-DSA passkeys on desktop for sites that request
them. No platform authenticator or certified hardware key does. No major
identity provider signs ID tokens with ML-DSA. 19 of 46 JWKS parser libraries
reject a whole key set that contains one `AKP` key (Raidiam, via
openid/connect #2153).

Agency guidance on hybrids differs: NSA CNSA 2.0 wants pure ML-KEM-1024 and
ML-DSA-87, BSI and ANSSI recommend hybrid, NIST leaves it to the application.
These come from secondary summaries. The design should allow both and default
to hybrid for key encapsulation.

## 5. Measurements

Run on this machine with Node 24.22.2 (OpenSSL 3.5.9), 400-byte message,
operations per second.

| Algorithm | Operation | noble (pure JS) | `node:crypto` | `crypto.subtle` |
|---|---|---|---|---|
| ML-DSA-44 | sign / verify | 194 / 666 | 923 / 4662 | 874 / 2874 |
| ML-DSA-65 | sign / verify | 100 / 401 | 612 / 3386 | 565 / 1817 |
| ML-DSA-87 | sign / verify | 77 / 224 | 542 / 2096 | 538 / 1517 |
| ML-KEM-768 | encaps / decaps | 1015 / 750 | 24403 / 16442 | not measured |
| ML-KEM-1024 | encaps / decaps | 696 / 587 | 19729 / 13824 | not measured |
| X-Wing | encaps / decaps | 178 / 186 | no native | |
| Ed25519 | sign / verify | | 17027 / 5591 | |
| ES256 | sign / verify | | 25739 / 8698 | |

- A pure-JS ML-DSA-65 signature blocks the event loop for about 10 ms and a
  verify for 2.5 ms. Native is 1.6 ms and 0.3 ms.
- Noble and Node interoperate: signatures made by each verified under the other
  for all three ML-DSA levels, using an `AKP` JWK built from noble's raw key.

Token size for a 201-byte session claim set, in characters:

| Format | Size |
|---|---|
| JWE `dir` + A256GCM (today) | 365 |
| JWS ES256 or EdDSA | 414 |
| JWS ML-DSA-44 | 3560 |
| JWS ML-DSA-65 | 4745 |
| JWS ML-DSA-87 | 6503 |
| JWE with ML-KEM-768 ciphertext | 1847 |
| JWE with X-Wing ciphertext | 1890 |

The cookie chunk size is 3933 (`cookies.ts:35`). ML-DSA-65 and ML-DSA-87 would
each need two chunks, and a browser sends them on every request.

Bundle cost of the opt-in entry (minified / gzip): ML-DSA-65 alone 23.4 / 9.1
KB, ML-KEM-768 alone 18.2 / 7.4 KB, both 29.4 / 11.3 KB, X-Wing 46.3 / 17.6 KB
(it pulls in X25519).

## 6. Design

### 6.1 Provider interface

Keys cross the interface as raw bytes: public keys in their standard encoding,
private keys as seeds. That matches RFC 9964, noble's `keygen(seed)` and the
`raw-seed` import in Node.

```ts
type Awaitable<T> = T | Promise<T>;

export interface CryptoProvider {
  readonly name: string;
  randomBytes?(length: number): Uint8Array;
  digest?(alg: HashAlg, data: Uint8Array): Awaitable<Uint8Array>;
  hmac?(alg: HashAlg, key: Uint8Array, data: Uint8Array): Awaitable<Uint8Array>;
  hkdf?(alg: HashAlg, ikm: Uint8Array, salt: Uint8Array, info: Uint8Array, length: number): Awaitable<Uint8Array>;
  aead?(alg: AeadAlg): Aead | undefined;
  signature?(alg: SignatureAlg): SignatureScheme | undefined;
  kem?(alg: KemAlg): Kem | undefined;
}

export interface SignatureScheme {
  generateKey(seed?: Uint8Array): Awaitable<{ publicKey: Uint8Array; seed: Uint8Array }>;
  sign(seed: Uint8Array, message: Uint8Array): Awaitable<Uint8Array>;
  verify(publicKey: Uint8Array, message: Uint8Array, signature: Uint8Array): Awaitable<boolean>;
}

export interface Kem {
  generateKey(seed?: Uint8Array): Awaitable<{ publicKey: Uint8Array; seed: Uint8Array }>;
  encapsulate(publicKey: Uint8Array): Awaitable<{ sharedSecret: Uint8Array; ciphertext: Uint8Array }>;
  decapsulate(seed: Uint8Array, ciphertext: Uint8Array): Awaitable<Uint8Array>;
}

/** A key that never enters the process, for KMS and HSM backends. */
export interface ExternalSigner {
  alg: SignatureAlg;
  kid: string;
  publicKey: Uint8Array;
  sign(message: Uint8Array): Promise<Uint8Array>;
}
```

Every member is optional. `crypto` takes a list and the first provider that
implements an algorithm wins:

```ts
import { defineAuth } from "@krate/auth";
import { node } from "@krate/auth/crypto/node";
import { pqc } from "@krate/auth/pqc";

export const auth = defineAuth({
  crypto: {
    providers: [node(), pqc()],        // noble() is always appended last
    passkeys: { algorithms: ["ML-DSA-65", "ES256", "EdDSA", "RS256"] },
    tokens: { alg: "ML-DSA-65" },
    seal: { kem: "X-Wing" },
  },
});
```

Rules:

- The algorithm table is resolved once in `resolveConfig`. A configured
  algorithm with no provider throws at startup with a hint naming the missing
  import, not at the first request.
- With no `crypto` key the behaviour and the bytes on the wire are exactly what
  they are today.
- PQ identifiers are only accepted when a provider supplies them, so an app
  that never imports `@krate/auth/pqc` or a native provider ships none of it.

### 6.2 Providers

| Entry | Backing | Use |
|---|---|---|
| built in | `@noble/*` | Default, runs everywhere |
| `@krate/auth/crypto/node` | `node:crypto` | Node and Bun. Fastest, no experimental warnings. On Node 24, ML-KEM keys need a fixed SPKI/PKCS#8 prefix because raw and JWK import for ML-KEM only arrive in Node 26 |
| `@krate/auth/crypto/webcrypto` | `crypto.subtle` | Workers, Deno, browsers. Uses `SubtleCrypto.supports()` |
| `@krate/auth/pqc` | `@noble/post-quantum` | Fallback where no native PQ exists. Optional peer dependency, bundled into this entry only |

When the core runs on a native provider, the noble chunks are no longer
reachable from `index.js` only if the default is imported lazily. That needs a
dynamic import of the noble provider, which is worth doing: it removes up to
64.6 KB from apps on a native runtime.

### 6.3 Keys

Asymmetric keys need management that `AUTH_SECRET` does not.

- **Derived keys (default).** Derive the 32-byte ML-DSA seed and the ML-KEM or
  X-Wing seed from `AUTH_SECRET` with HKDF and a per-algorithm label. No new
  secret to provision, rotation follows the existing secret list, and `kid` is
  the RFC 7638 thumbprint. The cost is that the signing key is only as
  protected as `AUTH_SECRET`.
- **Explicit keys.** `AUTH_SIGNING_KEYS` as a JWKS with seed-only `priv`, for
  teams that rotate signing keys independently. A `krate auth keygen` command
  can emit ML-KEM keys from Go 1.26; ML-DSA key generation has to run in the
  JS sidecar until Go 1.27.
- **External signers.** `ExternalSigner` for KMS. AWS KMS already signs with
  ML-DSA.

Validate every imported key: seed length, and that `pub` matches the key
derived from `priv`. RFC 9964 warns that a mismatched pair can leak the private
key.

### 6.4 Format agility

- JWE and JWS decode check `alg`/`enc` against the configured allowlist. The
  header never selects an algorithm the config did not allow, and `none` and
  symmetric/asymmetric confusion are rejected by construction because each key
  is bound to one algorithm.
- Sealed strings gain a prefix: `k1.<kid>.<base64url>`. A dot is not in the
  base64url alphabet, so existing unprefixed values still parse as version 0.
- ML-DSA in JOSE uses an empty context and hedged signing, per RFC 9964. Private
  formats use a non-empty context for domain separation.

### 6.5 ML-DSA in passkeys

- Add -48, -49, -50 to the verifier and make the offered list configurable and
  ordered (`passkeys.algorithms`).
- Reject a registration whose key algorithm was not in the offered list. Safari
  has been seen returning ES256 when only ML-DSA was requested, and the current
  check against the global list would accept that silently.
- Extend `test-authenticator.ts` with an ML-DSA key so ceremonies are covered
  end to end.
- Storage needs no migration (section 2).
- Reach today is 1Password on desktop. The value is being ready as
  authenticators arrive, with an ordered list that keeps classical fallbacks.

### 6.6 ML-DSA in issued tokens

This is a new capability, not a change to sessions.

- `auth.issueToken({ audience, claims, maxAge })` returns a JWS, and
  `auth.verifyToken()` checks one.
- `GET {basePath}/jwks` serves the public keys, so API routes, Go sidecars and
  other services verify without sharing `AUTH_SECRET`.
- Algorithms: `EdDSA` and `ES256` by default, `ML-DSA-44/65/87` opt-in.
- Tokens go in `Authorization` headers. The docs must state the size (3.5 to
  6.5K characters) and that common proxy header limits of 4K to 8K apply.
- Because many JWKS parsers reject sets containing `AKP` keys, either serve PQ
  keys at a separate path or make including them an explicit setting.
- During a migration, issue with the new algorithm while the JWKS still lists
  the old key, the same way secret rotation works now.
- Composite algorithms (`ML-DSA-65-ES256` and similar) can be added as another
  `SignatureAlg` once the JOSE draft is final. Not before; the identifiers are
  only requested.

### 6.7 ML-KEM

ML-KEM has the narrowest fit in a cookie-session library, so the scope is
deliberately small.

- A `Kem` primitive in the providers: ML-KEM-768, ML-KEM-1024, X-Wing.
- `sealTo(publicKey, plaintext)` / `open(ciphertext)`: KEM, then HKDF, then
  AES-256-GCM, in a Krate-private versioned envelope. Private formats do not
  depend on unfinished JOSE identifiers.
- An at-rest envelope option for the OAuth token columns and TOTP secrets. Note
  that plain symmetric sealing of `access_token` and `refresh_token` closes the
  larger gap and needs no PQ work at all; it should ship first. The KEM variant
  adds one thing: a web tier that can write but not read, when decryption
  happens in another service.
- JWE with `alg: ML-KEM-768` only behind an `experimental` flag, because the
  draft names may change.
- Default to X-Wing. A hybrid covers both an ML-KEM break and an implementation
  flaw in an unaudited pure-JS library, and it is what age ships. Allow pure
  ML-KEM-1024 for CNSA 2.0 style requirements.

## 7. Risks

| Risk | Mitigation |
|---|---|
| `@noble/post-quantum` is unaudited and not constant-time | Prefer native providers; keep the noble PQ path documented as a fallback; hybrid for KEM |
| Pure-JS signing blocks the event loop for 10 ms | Native provider, or keep ML-DSA off the per-request path |
| Async conversion touches public sync API | Keep `appleClientSecret` on the built-in ES256 path; add an async variant |
| Noble v2 migration changes ECDSA defaults (prehash, low-S, compact vs DER) | Golden vectors for WebAuthn and Apple secret before and after |
| Experimental native APIs change | Capability detection at startup, differential tests across providers in CI |
| Algorithm downgrade | Config allowlists, algorithm bound to key, no header-driven selection |
| JOSE ML-KEM names change | Private envelope by default, JWE form flagged experimental |
| Declarative config drift | New `auth.crypto` keys also go into `compiler/internal/config/auth.go` and its validation |

Testing needs known-answer vectors (NIST ACVP and Wycheproof for ML-KEM and
ML-DSA), cross-provider differential tests, and a byte-identical check on
existing tokens across the refactor.

## 8. Phases

| Phase | Content | Size | User-visible |
|---|---|---|---|
| 0 | `CryptoProvider`, async internals, noble v2, golden vectors | medium | No |
| 1 | `node()` and `webcrypto()` providers, lazy noble, startup resolution | medium | Faster, smaller |
| 2 | Allowlists, `kid`, seal version prefix, symmetric sealing of stored OAuth tokens | small | Hardening |
| 3 | `@krate/auth/pqc`, ML-DSA passkey verification, configurable algorithm list | small | First PQ feature |
| 4 | Signed tokens, JWKS endpoint, key derivation and explicit keys | large | New capability |
| 5 | `Kem`, `sealTo`, X-Wing, at-rest envelope | medium | Experimental |

Phases 0 to 3 are low risk and independent of any unfinished standard. Phase 4
is the largest and is a product decision as much as a crypto one. Phase 5
should wait for a concrete use.

## 9. Open decisions

1. Is a token issuer with JWKS in scope for `@krate/auth`? It is the only place
   ML-DSA signing has a real use. Without it, ML-DSA support is passkey
   verification only.
2. Derived keys from `AUTH_SECRET` as the default, or require explicit keys for
   asymmetric algorithms?
3. Should a native provider become the automatic default where available, or
   stay opt-in for a release?
4. Is ML-KEM-512 excluded for good? Workers and Bun do not offer it.
5. Minimum Node: noble v2 needs 20.19 when unbundled; the package says `>=20`.

## 10. Sources

Standards and guidance:

- RFC 9964, ML-DSA for JOSE and COSE: https://www.rfc-editor.org/rfc/rfc9964.html
- NIST IR 8547: https://nvlpubs.nist.gov/nistpubs/ir/2026/NIST.IR.8547.pdf
- NIST SP 800-227: https://csrc.nist.gov/pubs/sp/800/227/final
- WebAuthn Level 3: https://www.w3.org/TR/webauthn-3/
- draft-ietf-cose-pqc-kem: https://datatracker.ietf.org/doc/draft-ietf-cose-pqc-kem/
- draft-ietf-jose-hpke-encrypt: https://datatracker.ietf.org/doc/draft-ietf-jose-hpke-encrypt/
- draft-ietf-hpke-pq: https://datatracker.ietf.org/doc/draft-ietf-hpke-pq/
- draft-connolly-cfrg-xwing-kem: https://datatracker.ietf.org/doc/draft-connolly-cfrg-xwing-kem/
- draft-ietf-jose-pq-composite-sigs: https://datatracker.ietf.org/doc/draft-ietf-jose-pq-composite-sigs/
- draft-ietf-cose-sphincs-plus: https://datatracker.ietf.org/doc/draft-ietf-cose-sphincs-plus/
- openid/connect #2153: https://github.com/openid/connect/issues/2153

Runtimes and libraries:

- WICG Modern Algorithms: https://github.com/WICG/webcrypto-modern-algos
- Node.js crypto docs: https://nodejs.org/docs/latest/api/crypto.html
- Cloudflare Workers changelog: https://developers.cloudflare.com/changelog/post/2026-09-28-webcrypto-modern-algorithms/
- Bun Node compatibility: https://bun.com/docs/runtime/nodejs-compat
- Chrome intent to experiment: https://groups.google.com/a/chromium.org/g/blink-dev/c/TF8y175J3YU
- @noble/post-quantum: https://github.com/paulmillr/noble-post-quantum
- jose changelog: https://raw.githubusercontent.com/panva/jose/main/CHANGELOG.md
- Go 1.26 and 1.27 release notes: https://go.dev/doc/go1.26, https://go.dev/doc/go1.27

Adoption:

- 1Password post-quantum passkeys: https://1password.com/blog/post-quantum-passkeys
- Corbado, are passkeys quantum safe (secondary): https://www.corbado.com/blog/are-passkeys-quantum-safe
- Keycloak #50084 and #43692: https://github.com/keycloak/keycloak/issues/50084, https://github.com/keycloak/keycloak/issues/43692
- age specification: https://github.com/C2SP/C2SP/blob/main/age.md

Not verified against a primary source: the Deno version, the per-agency hybrid
positions, server-library ML-DSA versions other than `jose`, and the absence of
ML-DSA at major identity providers (absence of evidence only). The measurements
in section 5 are from one machine and one run.
