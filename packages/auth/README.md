# @krate/auth

Authentication for [Krate](https://krate.js.org): OAuth and OpenID Connect
providers, credentials, email magic links, Drizzle adapters, TOTP two-factor
authentication and passkeys.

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

Read the full guide at [krate.js.org/docs/features/authentication](https://krate.js.org/docs/features/authentication/).
