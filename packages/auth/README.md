# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/auth

Sign-in for Krate: OAuth, passwords, magic links, passkeys and two-factor.

[![npm](https://img.shields.io/npm/v/@krate/auth?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/auth) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Full guide](https://krate.js.org/docs/features/authentication/)

## Install

```sh
npm install @krate/auth

# or start a new app with it
npm create krate-app@latest my-app -- --with auth
```

## Example

Name the providers in `krate.config.ts`, and the paths that need a session:

```typescript
import { defineConfig } from "@krate/core";

export default defineConfig({
  auth: {
    providers: [{ id: "github" }, { id: "google" }],
    protect: [{ source: "/dashboard" }],
  },
});
```

Create `src/auth.ts`:

```typescript
import { defineAuth } from "@krate/auth";

export const auth = defineAuth({});
```

And the route `src/api/auth/[...all].ts`:

```typescript
import { auth } from "../../auth";

export const GET = auth.handlers.GET;
export const POST = auth.handlers.POST;
```

Put `AUTH_SECRET` in `.env`, and `AUTH_GITHUB_ID` and `AUTH_GITHUB_SECRET` for each provider. Protect
pages from the root `middleware` with `auth.middleware(request)`.

## What is in it

| For | What there is |
|---|---|
| **Providers** | `github`, `google`, `credentials`, `email`, `resend`, `passkey`, `genericOAuth` and more |
| **On the server** | `auth()`, `signIn`, `signOut`, `handlers`, `middleware` |
| **In the browser** | `signIn`, `signOut`, `getSession`, `twoFactor`, `registerPasskey`, `signInWithPasskey` from `@krate/auth/client` |
| **Databases** | Drizzle for SQLite, Postgres and MySQL, or memory for tests |
| **Tokens** | Signed tokens with a JWKS endpoint |

<details>
<summary><b>Every entry point</b></summary>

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

The post-quantum entry points (`@krate/auth/pqc`, `/ml-dsa`, `/ml-kem`, `/x-wing`) are in
[Labs](https://krate.js.org/docs/guides/labs/) and may change in minor releases. The rest of `@krate/auth` is not.

</details>

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
