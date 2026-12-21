# @krate/auth

Authentication for [Krate](https://krate.js.org): OAuth and OpenID Connect
providers, credentials, email magic links, Drizzle adapters, TOTP two-factor
authentication, passkeys, signed tokens with a JWKS endpoint, and optional post-quantum cryptography.

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](../../LICENSE)

```sh
npm install @krate/auth
```

Declare providers and options in `krate.config.ts`:

```typescript
import { defineConfig } from "@krate/core";

export default defineConfig({
  auth: {
    providers: [{ id: "github" }, { id: "google" }],
    protect: [{ source: "/dashboard" }],
  },
});
```

Set `AUTH_SECRET` and each provider's `AUTH_<PROVIDER>_ID` / `AUTH_<PROVIDER>_SECRET`
in `.env`.

Create the instance and mount it as an API route:

```typescript
import { defineAuth } from "@krate/auth";

export const auth = defineAuth({});
```

```typescript
import { auth } from "../../auth";

export const GET = auth.handlers.GET;
export const POST = auth.handlers.POST;
```

Save the route as `src/api/auth/[...all].ts` and the instance as `src/auth.ts`. Protect
pages from the root `middleware` with `auth.middleware(request)`.

Entry points:

- `@krate/auth`: `defineAuth` (`handlers`, `auth()`, `signIn`, `signOut`, `middleware`),
  provider functions (`github`, `google`, `credentials`, `email`, `resend`, `passkey`,
  `genericOAuth`, ...), `MemoryAdapter`.
- `@krate/auth/client`: browser `signIn`, `signOut`, `getSession`, `twoFactor`,
  `registerPasskey`, `signInWithPasskey`.
- `@krate/auth/drizzle` (plus `/sqlite`, `/pg`, `/mysql`, `/ddl`): Drizzle adapter and schemas.
- `@krate/auth/memory`: in-memory adapter for tests.
- `@krate/auth/redis`: `redisRateLimitStore({ client })` or `({ url })` for `rateLimit.store`, so
  sign-in limits are shared by every process. Not needed under `krate serve`, which has its own.
- `@krate/auth/tokens`: `generateSigningKey`, `createTokenVerifier` and `jwkThumbprint` for signed
  tokens (`auth.issueToken()`, the `GET /api/auth/jwks` route).
- `@krate/auth/seal`: `generateKemKey`, `sealTo` and `openSealed` to encrypt to a public key
  (X-Wing, ML-KEM). Pairs with `accounts.sealTokens` and `auth.openAccountToken(account, field)`.
- `@krate/auth/crypto/node`, `@krate/auth/crypto/webcrypto`: native crypto providers for
  `crypto.providers`.
- `@krate/auth/pqc` (plus `/ml-dsa`, `/ml-kem`, `/x-wing`): pure JS ML-DSA, ML-KEM and X-Wing,
  loaded only when imported.

The post-quantum entry points (`@krate/auth/pqc`, `/ml-dsa`, `/ml-kem`, `/x-wing`) are in [Labs](https://krate.js.org/docs/guides/labs/): outside the core stability promise, and their API may change in minor releases. The rest of `@krate/auth` is not in Labs.

Read the full guide at [krate.js.org/docs/features/authentication](https://krate.js.org/docs/features/authentication/).
