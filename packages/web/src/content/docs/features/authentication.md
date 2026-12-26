---
title: Authentication
description: Sign-in with OAuth, passwords, magic links, passkeys and two-factor authentication, configured from krate.config.
order: 12
---

# Authentication

`@krate/auth` adds sign-in to a Krate app. It follows the model of
NextAuth (Auth.js): a `defineAuth()` instance, provider objects, callbacks,
adapters, and a handler that serves `/api/auth/*`. It also ships what
NextAuth leaves to plugins: two-factor authentication, passkeys, route
protection driven by config, and a browser client.

- 56 built-in OAuth and OpenID Connect providers, plus a generic provider for any other.
- Credentials, email magic links and Resend.
- JWT sessions (encrypted, stored in a cookie) or database sessions.
- Drizzle adapter for SQLite, PostgreSQL and MySQL.
- TOTP two-factor authentication with backup codes.
- Passkeys (WebAuthn) with ES256, EdDSA and RS256, and optionally ML-DSA.
- Signed tokens other services verify with a public JWKS, and sealing to a public key.
- Pluggable cryptography: a native provider for speed, and opt-in post-quantum algorithms.
- Runs in Krate's embedded runtime, so API routes and middleware need no Node.js process.

## Quick start

`npx create-krate-app@latest my-app --with auth` starts a project with the setup
below, and `npx create-krate-app@latest add auth` puts it into an existing one. A whole app
around it, with a local account, is `--template dashboard`. By hand:

```sh
npm install @krate/auth
```

Declare the parts that are data in `krate.config.ts`:

```typescript
import { defineConfig } from "@krate/core";

export default defineConfig({
  auth: {
    providers: [{ id: "github" }, { id: "google" }],
    pages: { signIn: "/login" },
    protect: [{ source: "/dashboard" }],
  },
});
```

Create the instance in code. This is where callbacks, adapters and
credentials logic live:

```typescript
import { defineAuth } from "@krate/auth";

export const auth = defineAuth({});
```

Mount the handler as one catch-all API route:

```typescript
import { auth } from "../../auth";

export const GET = auth.handlers.GET;
export const POST = auth.handlers.POST;
```

Save that as `src/api/auth/[...all].ts`, and the instance above as
`src/auth.ts`. Protect pages with middleware:

```typescript
import { auth } from "./src/auth";

export function middleware(request: Request) {
  return auth.middleware(request);
}
```

Set the secret and the provider credentials in `.env`:

```sh
AUTH_SECRET=<output of: openssl rand -base64 33>
AUTH_GITHUB_ID=
AUTH_GITHUB_SECRET=
AUTH_GOOGLE_ID=
AUTH_GOOGLE_SECRET=
```

Register `http://localhost:3000/api/auth/callback/github` (and the same path
for each provider) as the OAuth redirect URI. Visit
`/api/auth/signin` for the built-in sign-in page, or build your own and use
the [browser client](#browser-client).

## Configuration

Everything that is plain data goes in the `auth` key of `krate.config.ts`.
The compiler validates it (unknown keys are warned about, invalid values fail
the build) and delivers it to your API routes, middleware, server actions and
server-rendered pages, even when the block only sets options such as `pages`
or `session` for providers defined in code. Anything that needs a function
stays in `defineAuth()`, which includes `crypto`, `tokens` and `accounts`
(they hold providers, keys and functions). When both set the same option, the
code wins. Lists such as `protect` are merged.

| Key | Default | Description |
|-----|---------|-------------|
| `enabled` | `true` when something is configured | Set `false` to turn the handlers and middleware off |
| `basePath` | `"/api/auth"` | Where the handler is mounted |
| `trustHost` | `false` | Trust the request host. Needed in production unless `AUTH_URL` is set |
| `debug` | `false` | Log debug messages |
| `providers` | `[]` | `{ id, type?, name?, enabled?, options? }`, see [Providers](#providers) |
| `session.strategy` | `"jwt"`, or `"database"` when an adapter is set | Where the session lives |
| `session.maxAge` | 30 days | Seconds a session stays valid |
| `session.updateAge` | 1 day | Seconds between session refreshes |
| `pages` | built-in pages | `signIn`, `signOut`, `error`, `verifyRequest`, `newUser`, `twoFactor` |
| `cookies` | secure on https | `prefix`, `secure`, `sameSite`, `domain` |
| `adapter.dialect` | none | `"sqlite"`, `"postgres"` or `"mysql"` |
| `adapter.tables` | `user`, `account`, ... | Rename tables: `users`, `accounts`, `sessions`, `verificationTokens`, `authenticators`, `twoFactors` |
| `twoFactor` | off | See [Two-factor authentication](#two-factor-authentication) |
| `passkeys` | off | See [Passkeys](#passkeys) |
| `protect` | `[]` | See [Protecting routes](#protecting-routes) |
| `rateLimit` | 20 per 60 seconds | `enabled`, `max`, `window` (seconds), see [Rate limits](#rate-limits) |
| `redirects` | none | `signedIn`, `signedOut`, `allowed` (extra origins callback URLs may use) |
| `linking.automatic` | `false` | Link a provider account to an existing user with the same email |

Secrets never belong in config. A provider option named `clientSecret`,
`secret`, `password`, `apiKey`, `privateKey` or `token` fails the build with a
hint to use an environment variable instead, because config values are
compiled into the server bundle.

`session.strategy: "database"`, `twoFactor.enabled` and `passkeys.enabled`
all need `adapter.dialect`, and the build says so when it is missing. The
dialect in config only declares intent and names the tables. The adapter
itself is created in code, as shown below.

## Environment variables

| Variable | Purpose |
|----------|---------|
| `AUTH_SECRET` | Required. Encrypts sessions and signs state. A list is accepted in code for rotation |
| `AUTH_SIGNING_KEYS` | Private keys for [signed tokens](#signed-tokens): a JWK Set (`{"keys":[...]}`) or an array of JWKs |
| `AUTH_URL` | Public URL of the app. Set it in production |
| `AUTH_TRUST_HOST` | `true` to trust the request host (behind a proxy you control) |
| `AUTH_<PROVIDER>_ID` | OAuth client id, for example `AUTH_GITHUB_ID` |
| `AUTH_<PROVIDER>_SECRET` | OAuth client secret |
| `AUTH_<PROVIDER>_ISSUER` | Issuer or base URL for providers that need one |
| `AUTH_RESEND_KEY` | API key for the Resend provider |
| `AUTH_DEBUG` | `true` to log debug messages |

`NEXTAUTH_SECRET` and `NEXTAUTH_URL` are read as fallbacks, and the older
`<PROVIDER>_CLIENT_ID` and `<PROVIDER>_CLIENT_SECRET` names work as well.

## Providers

Declare a built-in provider by id. Its credentials come from the environment:

```typescript
auth: {
  providers: [
    { id: "github" },
    { id: "google", options: { scope: "openid email profile" } },
    { id: "okta", name: "Company SSO" },
  ],
}
```

Built-in ids: `42-school`, `apple`, `asgardeo`, `atlassian`, `auth0`,
`authentik`, `azure-ad-b2c`, `bitbucket`, `box`, `cognito`, `coinbase`,
`descope`, `discord`, `dribbble`, `dropbox`, `duende-identityserver6`,
`facebook`, `fusionauth`, `github`, `gitlab`, `google`, `hubspot`,
`huggingface`, `kakao`, `keycloak`, `kinde`, `line`, `linkedin`, `logto`,
`mastodon`, `mattermost`, `microsoft-entra-id`, `naver`, `netlify`, `notion`,
`okta`, `onelogin`, `orcid`, `osu`, `patreon`, `pinterest`, `reddit`,
`roblox`, `salesforce`, `slack`, `spotify`, `strava`, `twitch`, `twitter`,
`webex`, `wikimedia`, `workos`, `yandex`, `zitadel`, `zoho` and `zoom`.

Providers that run on your own tenant or instance take their issuer from
`AUTH_<PROVIDER>_ISSUER` (Auth0, Okta, Keycloak, Cognito, Authentik, GitLab
self-hosted, Mastodon, Mattermost and similar). Microsoft Entra ID reads
`options.tenantId` and defaults to the multi-tenant endpoint.

The same providers are exported as functions when you want code-level control:

```typescript
import { defineAuth, github, google } from "@krate/auth";

export const auth = defineAuth({
  providers: [
    github({ allowDangerousEmailAccountLinking: false }),
    google({ clientId: process.env.GOOGLE_ID, clientSecret: process.env.GOOGLE_SECRET }),
  ],
});
```

### Any other OAuth or OpenID Connect service

```typescript
auth: {
  providers: [
    { id: "acme", type: "oidc", options: { issuer: "https://sso.acme.example" } },
    {
      id: "legacy",
      type: "oauth",
      options: {
        authorization: "https://legacy.example/oauth/authorize",
        token: "https://legacy.example/oauth/token",
        userinfo: "https://legacy.example/api/me",
        scope: "profile email",
      },
    },
  ],
}
```

Use `genericOAuth()` in code when you need a `profile` function to map the
provider's response to a user.

Authorization uses the code flow with PKCE and a state cookie, and a nonce
for OpenID Connect. The ID token's issuer, audience, expiry and nonce are
validated. Its signature is not, because the token is received directly from
the token endpoint over TLS (OpenID Connect Core, section 3.1.3.7).

### Sign in with Apple

Apple wants a client secret that is a short-lived JWT. Generate it from the
`.p8` key:

```typescript
import { apple, appleClientSecret } from "@krate/auth";

const clientSecret = appleClientSecret({
  teamId: process.env.APPLE_TEAM_ID!,
  keyId: process.env.APPLE_KEY_ID!,
  clientId: process.env.AUTH_APPLE_ID!,
  privateKey: process.env.APPLE_PRIVATE_KEY!,
});

export const auth = defineAuth({ providers: [apple({ clientSecret })] });
```

The secret is valid for up to six months, so regenerate it when the app
starts rather than storing it.

### Credentials

Checking a password is your code, so credentials providers are declared in
`defineAuth()`:

```typescript
import { defineAuth, credentials } from "@krate/auth";
import { verifyPassword } from "./lib/passwords";
import { findUserByEmail } from "../db/queries/users";

export const auth = defineAuth({
  providers: [
    credentials({
      async authorize({ email, password }) {
        const user = await findUserByEmail(email);
        if (!user || !(await verifyPassword(password, user.passwordHash))) return null;
        return { id: user.id, name: user.name, email: user.email };
      },
    }),
  ],
});
```

Return `null` for a failed sign-in. Do not say which half was wrong. Failed
attempts are rate limited per client address and per email.

### Email magic links

The email provider needs an adapter, because the one-time token is stored
hashed in the verification token table:

```typescript
import { defineAuth, resend } from "@krate/auth";

export const auth = defineAuth({
  adapter,
  providers: [resend({ from: "App <login@example.com>" })],
});
```

`resend()` reads `AUTH_RESEND_KEY`. For another service use `email({
sendVerificationRequest })` and send the `url` you are given. Links expire
after 24 hours (`maxAge`) and work once. Addresses are trimmed and lowercased.

## Sessions

With the JWT strategy the session is an encrypted token (AES-256-GCM, key
derived from `AUTH_SECRET`) in an `HttpOnly` cookie, split across cookies when
it grows past 4 KB. With the database strategy the cookie holds an opaque id
and the row lives in your database.

Read the session on the server:

```typescript
import { auth } from "../auth";

export async function GET(request: Request) {
  const session = await auth.auth(request);
  if (!session) return Response.json({ error: "unauthorized" }, { status: 401 });
  return Response.json({ id: session.user.id, email: session.user.email });
}
```

In a server component, a server action or a route handler, call `auth()` with no
argument: it reads the session of the request being served, like Auth.js `auth()`.
In a server action or a route handler it also refreshes a database session
cookie that is due. The `auth.auth(request)` form keeps working everywhere else
(API routes on the embedded runtime that receive a `Request`, middleware).

```typescript
import { auth } from "../auth";

export default async function Account() {
  const session = await auth.auth();
  if (!session) return <a href="/signin">Sign in</a>;
  return <p>{session.user.email}</p>;
}
```

The session has the shape `{ user: { id, name, email, image, role?,
twoFactorEnabled? }, expires }`. Add your own fields with callbacks:

```typescript
export const auth = defineAuth({
  callbacks: {
    jwt({ token, user }) {
      if (user) token.plan = user.plan;
      return token;
    },
    session({ session, token }) {
      return { ...session, plan: token?.plan };
    },
  },
});
```

| Callback | Use |
|----------|-----|
| `signIn({ user, account, profile })` | Return `false` to deny, or a path to redirect to |
| `redirect({ url, baseUrl })` | Control where users land after sign-in or sign-out |
| `jwt({ token, user, account, trigger })` | Add claims. `trigger` is `"signIn"`, `"signUp"` or `"update"` |
| `session({ session, token, user })` | Shape what `auth()` and `/api/auth/session` return |
| `authorized({ request, auth })` | Decide per request in middleware |

Events (`signIn`, `signOut`, `createUser`, `updateUser`, `linkAccount`,
`session`, `twoFactorEnabled`, `twoFactorDisabled`, `passkeyRegistered`) are
passed to `events` for side effects such as audit logs.

## Signing in and out on the server

`auth.signIn(provider, { redirectTo })` and `auth.signOut({ redirectTo })` run
the same flow as the CSRF-protected `POST /api/auth/signin/:provider` and
`POST /api/auth/signout`, from a server action or a route handler (the server
action origin check replaces the CSRF token). They set the same cookies, then
redirect: an OAuth sign-in redirects to the provider, a sign-out clears the
session cookie and redirects to `redirectTo`.

```typescript
// src/api/signin/discord.ts
import { auth } from "../../auth";

export async function GET() {
  await auth.signIn("discord", { redirectTo: "/dashboard" });
}
```

```tsx
function SignOutButton() {
  async function signOutAction() {
    "use server";
    await auth.signOut({ redirectTo: "/" });
  }
  return <form action={signOutAction}><button>Sign out</button></form>;
}
```

- Both throw Krate's redirect signal, so code after the `await` does not run.
  Pass `redirect: false` to get the target URL back instead.
- `signIn()` also takes the credentials or email fields
  (`signIn("credentials", { email, password, redirectTo })`), or the `FormData`
  of a form action as Auth.js does (`signIn("credentials", formData)`, with
  `redirectTo` and `redirect` read from its fields too), and, as a third
  argument, extra authorization parameters (`{ prompt: "consent" }`).
- A failed sign-in throws an `AuthError` instead of redirecting to the error
  page: `error.type` (the same value as `error.code`) is `"CredentialsSignin"`
  when `authorize()` returns `null` or throws, or the error page code, such as
  `"AccessDenied"` when `callbacks.signIn` denies it:

  ```typescript
  import { AuthError } from "@krate/auth";

  export async function authenticate(_state: string | undefined, formData: FormData) {
    "use server";
    try {
      await signIn("credentials", formData);
    } catch (error) {
      if (error instanceof AuthError) {
        return error.type === "CredentialsSignin" ? "Invalid credentials." : "Something went wrong.";
      }
      throw error; // the redirect signal of a successful sign-in
    }
  }
  ```
- A call with no provider redirects to `pages.signIn`.
- They need the request scope Krate sets up for server actions and route
  handlers on the Node and embedded runtimes; a server component can only read
  (`auth()`). Elsewhere, pass nothing and use the [browser client](#browser-client).
- A server action may redirect to an absolute URL this way (the provider). A
  redirect a server action only returns (`{ redirect }`) must still be a path of
  your site.

`callbacks.signIn` runs after the user and account rows exist (Auth.js runs it
first), so a denied sign-in leaves the row behind and creates no session.

## Database adapter

```typescript
import { createClient } from "@libsql/client";
import { drizzle } from "drizzle-orm/libsql";
import { DrizzleAdapter, createSqliteSchema } from "@krate/auth/drizzle";

export const schema = createSqliteSchema();
export const db = drizzle(createClient({ url: process.env.DATABASE_URL! }));
export const adapter = DrizzleAdapter(db, schema);
```

Pass `adapter` to `defineAuth({ adapter })`. Use `createPgSchema()` with a
`drizzle-orm/node-postgres` or PGlite client for PostgreSQL, and
`createMysqlSchema()` for MySQL. The adapter is tested against SQLite (libsql)
and PostgreSQL (PGlite). The MySQL schema and DDL are generated and checked,
but the suite has no live MySQL server, so try it against yours before relying
on it.

Export the tables from your schema file so `drizzle-kit` includes them in
migrations:

```typescript
import { createSqliteSchema } from "@krate/auth/drizzle/sqlite";

export const { users, accounts, sessions, verificationTokens, authenticators, twoFactors } =
  createSqliteSchema();
```

For quick starts and tests, `authTablesSql(dialect)` from
`@krate/auth/drizzle/ddl` returns `CREATE TABLE IF NOT EXISTS` statements.
`MemoryAdapter()` from `@krate/auth/memory` keeps everything in memory for
development.

If you rename tables with `auth.adapter.tables`, the schema factories read the
names while running under Krate. Tools that run outside Krate, such as
`drizzle-kit`, do not see your config, so pass the same names to the factory:
`createSqliteSchema({ users: "app_users" })`.

Emails are stored lowercased. A provider account is unique on `(provider,
providerAccountId)`.

### Account linking

If a user signs in with a provider whose email already belongs to another
account, sign-in fails with `OAuthAccountNotLinked`. This stops someone from
taking over an account through a provider that does not verify emails. Set
`linking.automatic` or a provider's `allowDangerousEmailAccountLinking` only
for providers that do verify them. A user who is already signed in can link
another provider by signing in with it.

## Protecting routes

List rules in config and call `auth.middleware`. Patterns match a path and
everything below it:

```typescript
auth: {
  protect: [
    { source: "/admin", roles: ["admin"], status: 404 },
    { source: "/api/private", status: 401 },
    { source: "/account", redirect: "/login" },
    { source: "/dashboard" },
  ],
}
```

| Pattern | Matches |
|---------|---------|
| `/dashboard` | `/dashboard` and everything below it |
| `/users/:id` | One segment, and below |
| `/users/*` | Exactly one segment |
| `/docs/**` or `/docs/:path*` | Any depth |
| `/files/:rest+` | At least one more segment |

The first matching rule wins. Anonymous users get a redirect to the sign-in
page with `callbackUrl` for pages, or `401` for API requests and requests
that accept JSON. `redirect` sends them to a specific page, and `status`
answers with `401`, `403` or `404` instead. `roles` compares against
`session.user.role` and answers `403` (or `404`) when it does not match. The
auth routes themselves are never blocked.

For logic that does not fit a rule, use the `authorized` callback. It runs for
every request the middleware sees (`request.nextUrl` is set, as in Auth.js):

```typescript
export const auth = defineAuth({
  callbacks: {
    authorized({ request, auth }) {
      if (new URL(request.url).pathname.startsWith("/members")) return Boolean(auth);
      return true;
    },
  },
});
```

Return `true` to allow, `false` to send the user to sign in, or a `Response`.
Middleware fails closed: if the session cannot be read it answers `503`.
With database sessions the adapter is called from middleware, so run
middleware on a runtime where your database driver works. See
[Middleware](/docs/features/middleware/).

### Protection without JavaScript

`krate serve` checks the rules itself when the middleware module does nothing
but call `auth.middleware`, as in the example at the top of this page or with
`export default auth.middleware`. Anonymous requests are refused before
JavaScript runs, and a signed-in visitor gets a static or cached page straight
from the server. For pages and API routes that do run JavaScript, the server
passes the session it verified along, so it is not decrypted twice.

The answers are the same ones the middleware gives. The middleware still runs
for what only your code can decide:

- a `callbacks.authorized` callback (every request the middleware matches)
- a `callbacks.session` callback or `events.session` (signed-in requests)
- database sessions, a custom `jwt.decode` or your own cryptography provider
  (requests that carry a session cookie)
- a session older than `updateAge`, which gets a new cookie

A middleware function with any logic of its own runs for every request, and so
does all middleware in `krate dev`. Responses for protected pages are sent with
`Cache-Control: private, no-cache`, so a CDN does not store them.

Rules without middleware protect nothing. `krate serve` prints a warning when
`auth.protect` is set and the project has no middleware.

## Rate limits

Sign-in, verification and ceremony endpoints accept `rateLimit.max` attempts
per `rateLimit.window` seconds, counted by client address and, where there is
one, by account. Two-factor endpoints accept at most 5.

Under `krate serve` the server does the counting, so all of the app's workers
share one limit, and a flood from one address is refused before it reaches
JavaScript. With [`cache.adapter: "redis"`](/docs/guides/caching-and-revalidation/)
the counters are kept in that Redis and every instance shares them. Behind a
reverse proxy set `server.trustProxy` (and `server.trustedProxies` when there is
more than one), or every visitor has the proxy's address.

On other servers the counters live in each process. Give `defineAuth` a shared
store instead:

```typescript
import { defineAuth } from "@krate/auth";
import { redisRateLimitStore } from "@krate/auth/redis";

export const auth = defineAuth({
  rateLimit: { store: redisRateLimitStore({ url: process.env.REDIS_URL }) },
});
```

| Option | Default | Description |
|--------|---------|-------------|
| `client` | none | Your ioredis, node-redis, Bun or `@upstash/redis` client |
| `url` | none | `redis://` or `rediss://`, when there is no `client`. Needs `node:net` (Node.js, Bun, Deno) |
| `prefix` | `"krate-auth:rl:"` | Prepended to every key |
| `timeoutMs` | `1000` | How long an attempt waits for Redis |

Keys are hashed, so Redis holds no emails or addresses. When Redis does not
answer, attempts are counted in the process until it does. Any object with a
`consume(key, max, windowSeconds)` method that resolves to
`{ allowed, retryAfter }` works as a store (the `RateLimitStore` type).

## Two-factor authentication

Enable it in config and create the adapter with two-factor storage (the
Drizzle adapter has it):

```typescript
auth: {
  adapter: { dialect: "sqlite" },
  twoFactor: { enabled: true, issuer: "My App" },
}
```

Users enrol while signed in:

| Request | Result |
|---------|--------|
| `POST /api/auth/2fa/setup` | A new secret and an `otpauth://` URL to show as a QR code |
| `POST /api/auth/2fa/enable` with `{ code }` | Confirms the code, returns 10 backup codes once |
| `GET /api/auth/2fa/status` | `{ enabled, pending, backupCodesRemaining, required }` |
| `POST /api/auth/2fa/backup-codes` with `{ code }` | Replaces the backup codes. Needs a current app code |
| `POST /api/auth/2fa/disable` with `{ code }` | Turns it off. Accepts an app code or a backup code |

After enrolment, every sign-in method (credentials, OAuth, magic links) stops
short of creating a session and redirects to `/api/auth/2fa`, or to
`pages.twoFactor`. The user submits an app code or a backup code to
`POST /api/auth/2fa/verify`, and only then receives the session. A sign-in that
used a user-verified passkey counts as two factors and skips the challenge.

Details that matter:

- Codes are RFC 6238 TOTP (SHA-1, 6 digits, 30 seconds by default; SHA-256 and
  SHA-512 are available). The window accepts one step either side.
- A code is accepted once. The last used step is stored, so a code that was
  just used cannot be replayed.
- The shared secret is encrypted at rest with a key derived from `AUTH_SECRET`.
  Changing the secret without keeping the old one in the rotation list makes
  enrolled secrets unreadable. Secrets written after you upgrade use a new
  `k1.` format that an older `@krate/auth` version cannot read, so rolling back
  loses access to the 2FA secrets enrolled since the upgrade (session cookies
  are not affected).
- Backup codes are stored as salted hashes and each works once.
- Verification attempts are limited to 5 per window for each user.
- With `twoFactor.required`, signed-in users who have not enrolled get
  `session.user.twoFactorSetupRequired: true`. Enforce it in the `authorized`
  callback or in your UI.

## Passkeys

```typescript
auth: {
  adapter: { dialect: "sqlite" },
  passkeys: { enabled: true, rpName: "My App" },
}
```

Passkeys can create an account, sign a user in without a username
(discoverable credentials), and be added to an existing account. Defaults are
`userVerification: "preferred"`, `residentKey: "required"` and a 60 second
timeout. `rpId` defaults to the host name, and `origins` lists extra origins
allowed to run the ceremony (for example a separate front end).

| Request | Purpose |
|---------|---------|
| `POST /api/auth/passkey/register/options` | Start registration. Signed in: adds a passkey. Anonymous: creates an account (`email`, `name` optional) |
| `POST /api/auth/passkey/register/verify` | Finish registration with the browser's credential |
| `POST /api/auth/passkey/authenticate/options` | Start a sign-in |
| `POST /api/auth/passkey/authenticate/verify` | Finish a sign-in |
| `GET /api/auth/passkey/list` | The signed-in user's passkeys |
| `POST /api/auth/passkey/delete` with `{ credentialID }` | Remove one of their own passkeys |

The server verifies the challenge, origin, relying party hash, user presence,
user verification when required, and the signature. The signature counter
must increase, which detects cloned authenticators. Each challenge is stored
once and consumed on use, so a captured request cannot be replayed.

Known limits: attestation statements are not verified (the server records the
format and trusts the credential, which is how sign-in passkeys are normally
used), and an anonymous registration for an email that already has an account
answers `409` so the person signs in and adds the passkey from their account.

### Passkey algorithms

`passkeys.algorithms` lists the signature algorithms the server offers when a
passkey is created and accepts when one signs in, most preferred first. The
default is `["ES256", "EdDSA", "RS256"]`. The ML-DSA entries (`ML-DSA-44`,
`ML-DSA-65`, `ML-DSA-87`) use the COSE identifiers -48, -49 and -50 from
RFC 9964 and need a provider that supplies them, see
[Post-quantum cryptography](#post-quantum-cryptography).

```typescript
import { defineAuth } from "@krate/auth";
import { node } from "@krate/auth/crypto/node";
import { pqc } from "@krate/auth/pqc";

export const auth = defineAuth({
  crypto: { providers: [node(), pqc()] },
  passkeys: {
    enabled: true,
    rpName: "My App",
    algorithms: ["ES256", "EdDSA", "ML-DSA-65", "RS256"],
  },
});
```

The list governs both registration and sign-in. Removing an algorithm stops
existing passkeys of that type from signing in, so only shrink it when you
are sure no user holds one. Very few authenticators create ML-DSA passkeys
today, so keep the classical algorithms in the list: an authenticator picks
the first entry it supports, and a list of ML-DSA alone leaves most devices
unable to register.

## Cryptography providers

Everything `@krate/auth` does with keys, hashes and ciphers goes through a
small set of providers. With no configuration it uses a pure JavaScript one
that ships in the package and runs everywhere, so most apps need nothing here.
List other providers when you want a faster native implementation or an
algorithm the built-in one does not have:

```typescript
import { defineAuth } from "@krate/auth";
import { node } from "@krate/auth/crypto/node";

export const auth = defineAuth({
  crypto: { providers: [node()] },
});
```

| Provider | Import | Use it on |
|----------|--------|-----------|
| Built-in | nothing | Anywhere. The default, always tried last. Classical algorithms only |
| `node()` | `@krate/auth/crypto/node` | Node.js and Bun. The fastest option, it uses `node:crypto` |
| `webcrypto()` | `@krate/auth/crypto/webcrypto` | Cloudflare Workers, Deno and other runtimes with the Web Crypto API |
| `pqc()` | `@krate/auth/pqc` | Any runtime, to add post-quantum algorithms in pure JavaScript |

The first provider in the list that supplies an algorithm wins, and the
built-in one comes last. A provider only serves what its runtime supports, so
`[node(), pqc()]` uses Node's native ML-DSA where it exists and the JavaScript
version where it does not. The wire formats are identical under every
provider: a session sealed with `node()` opens with the built-in provider, and
a token signed by one verifies with another.

If your config needs an algorithm that no provider supplies, the instance
throws an `UnsupportedAlgorithm` error that names the import to add. It does
this when the config is resolved (the first time the instance is used), not in
the middle of a sign-in. The signing keys of [signed tokens](#signed-tokens)
are checked the first time a token is issued or verified. `crypto` is an
option of `defineAuth()` only, not of `krate.config.ts`.

## Post-quantum cryptography

> **Labs.** The post-quantum options (`@krate/auth/pqc`, ML-DSA passkeys, ML-KEM and X-Wing sealing) are in [Labs](/docs/guides/labs/): outside the core stability promise, and their API may change in minor releases. The rest of `@krate/auth` is not in Labs.

Turning nothing on here is a reasonable position. Sessions, the OAuth check
cookies and sealed TOTP secrets are AES-256-GCM with keys derived through
HKDF-SHA-256, and a quantum computer does not break those. What a quantum
attacker could break is public-key cryptography, and the parts of
`@krate/auth` that use it are passkey signatures, signed tokens, and sealing
to a public key. Those are the three places you can opt in:

- ML-DSA (FIPS 204) signatures at three sizes, `ML-DSA-44`, `ML-DSA-65` and
  `ML-DSA-87`, for [passkeys](#passkey-algorithms) and
  [signed tokens](#signed-tokens).
- ML-KEM (FIPS 203) in `ML-KEM-768` and `ML-KEM-1024`, and the hybrid X-Wing
  (ML-KEM-768 with X25519), for [sealing](#sealing).

There are two ways to get them. `@krate/auth/pqc` is pure JavaScript
(`@noble/post-quantum`) and works on every runtime. It is only loaded when you
import it, so apps that do not opt in pay nothing. `node()` and `webcrypto()`
supply ML-DSA and ML-KEM natively where the runtime has them: Node.js 24.7 or
later built against OpenSSL 3.5, and Cloudflare Workers behind the
`webcrypto_modern_algorithms` compatibility flag. Put the native provider
first and the JavaScript one after it:

```typescript
import { defineAuth } from "@krate/auth";
import { node } from "@krate/auth/crypto/node";
import { pqc } from "@krate/auth/pqc";

export const auth = defineAuth({
  crypto: { providers: [node(), pqc()] },
});
```

`@krate/auth/pqc` also has the narrower entry points `/ml-dsa`, `/ml-kem` and
`/x-wing`, each exporting the provider for just that family (`mlDsa()`,
`mlKem()`, `xWing()`). The native providers never supply X-Wing, so it always
comes from `pqc()`.

Things to know:

- Under `krate serve`, `@krate/auth/pqc` signs, verifies, seals and opens in
  the server's native code and uses JavaScript only when that fails. Nothing
  changes in your code or in the formats.
- `@noble/post-quantum` has not been independently audited. Neither have the
  RustCrypto crates the server uses.
- Pure JavaScript signing is not constant time, and it is roughly an order of
  magnitude slower than a native implementation. Prefer a native provider for
  anything that signs, such as token issuing.
- ML-KEM-512 is not offered.

## Signed tokens

The session cookie is for the browser and only your app can read it. Signed
tokens are for the other side of the fence: when another service, or a Go API
route, has to know who the user is without holding `AUTH_SECRET`, the app
issues a short-lived JWS signed with a private key, and the service checks it
with the public key it fetches from a JWKS endpoint. They are not a
replacement for the session cookie, which stays the way users stay signed in.

Generate a key once and keep the private half in the environment:

```typescript
import { generateSigningKey } from "@krate/auth/tokens";

const { privateJwk, publicJwk } = await generateSigningKey("EdDSA");
console.log(JSON.stringify({ keys: [privateJwk] }));
```

Store that JSON as `AUTH_SIGNING_KEYS`. `generateSigningKey` takes `EdDSA`,
`ES256`, `ML-DSA-44`, `ML-DSA-65` or `ML-DSA-87` (the ML-DSA ones need a
provider, pass it as `{ crypto: [pqc()] }`). Keys are never derived from
`AUTH_SECRET`: a leaked session secret must not let anyone mint tokens that
other services trust.

Issue a token from a server action, a route handler or any code that knows the
user:

```typescript
import { defineAuth } from "@krate/auth";

export const auth = defineAuth({
  tokens: {
    issuer: "https://app.example.com",
    audience: "billing",
    maxAge: 300,
  },
});

// In a route handler, for the signed-in user:
const token = await auth.issueToken({ claims: { plan: "pro" } });
// Anywhere, for a known user:
const other = await auth.issueToken({ subject: "user-42", audience: "reports" });
```

| `tokens` option | Default | Description |
|-----------------|---------|-------------|
| `keys` | `AUTH_SIGNING_KEYS` | The key ring: private JWKs, public JWKs (verify only) or `ExternalSigner` objects. The first entry signs |
| `issuer` | origin of `AUTH_URL` | The `iss` claim. Set it explicitly in production |
| `audience` | none | Default `aud` for issued tokens, and the one `verifyToken` expects |
| `maxAge` | `300` | Lifetime of issued tokens, in seconds. Must be a finite number above 0 |
| `clockTolerance` | `5` | Allowed clock skew when verifying, in seconds. Must be a finite number, 0 or more |
| `jwks.enabled` | `true` | Serve the key set at `{basePath}/jwks` |
| `jwks.separatePostQuantum` | `false` | Serve ML-DSA keys at `{basePath}/jwks/pq` instead of in `/jwks` |

`issueToken` without a `subject` uses the signed-in user and throws an
`AuthError` with code `Unauthenticated` when there is none. It refuses extra
claims named `iss`, `sub`, `aud`, `iat`, `nbf`, `exp` or `jti`. The matching
`auth.verifyToken(token, { audience })` resolves to the claims, or `null` for
any invalid token, and `auth.jwks()` returns the public key set that
`GET /api/auth/jwks` serves (cached for five minutes).

A service that receives the token needs only `@krate/auth/tokens` and the URL:

```typescript
import { createTokenVerifier } from "@krate/auth/tokens";

const verify = createTokenVerifier({
  jwks: "https://app.example.com/api/auth/jwks",
  algorithms: ["EdDSA"],
  issuer: "https://app.example.com",
  audience: "billing",
});

export async function handle(request: Request) {
  const token = request.headers.get("authorization")?.replace(/^Bearer /, "") ?? "";
  const claims = await verify(token);
  if (!claims) return new Response("unauthorized", { status: 401 });
  return Response.json({ user: claims.sub });
}
```

`algorithms` is a required allowlist. A token whose `alg` is not listed, or
whose key is of another algorithm, is rejected. The verifier throws when
creating it if an algorithm in the list has no provider (add `{ crypto: [pqc()] }`
for ML-DSA). The key set is fetched over https (the response is read through a
1 MB cap), cached for `cacheTtl` seconds (300), and refetched at most every 30
seconds when a token names an unknown key. If refreshing keeps failing, the
last good set stays in use for `maxStale` more seconds (3600). After that the
verifier returns `null` for every token until a fetch succeeds, so a retired
key is not trusted forever while the endpoint is unreachable. `clockTolerance`,
`cacheTtl` and `maxStale` must be finite numbers of 0 or more, or creating the
verifier throws. Any other language can verify the same tokens with a JOSE
library and the JWKS URL.

### Rotating keys

The key ring is ordered: the first key signs, and every key is published.
Rotate in this order so no verifier ever sees a token it cannot check:

1. Generate the new key and add it at the end of `AUTH_SIGNING_KEYS`. It is
   published but does not sign yet.
2. Wait for the JWKS caches to refresh (five minutes by default).
3. Move the new key to the front. New tokens use it.
4. After the longest token lifetime has passed, remove the old key.

### Keys in a KMS or HSM

A key that must not enter the process is an `ExternalSigner`. Give it the raw
public key and a `sign` function:

```typescript
import { defineAuth } from "@krate/auth";
import type { ExternalSigner } from "@krate/auth";
import { kms, loadPublicKey } from "./lib/kms";

const signer: ExternalSigner = {
  alg: "ES256",
  kid: "kms-2026-01",
  publicKey: await loadPublicKey(), // 65-byte uncompressed point
  sign: (message) => kms.sign(message), // 64-byte r||s
};

export const auth = defineAuth({ tokens: { keys: [signer], issuer: "https://app.example.com" } });
```

Signatures must be in the JOSE encoding: for ES256 that is the raw 64-byte
`r || s`, not the DER form most KMS APIs return (convert it, `issueToken`
rejects a DER signature with a message that says so). EdDSA signatures are 64
bytes and ML-DSA signatures have the fixed FIPS 204 sizes. `kid` defaults to
the RFC 7638 thumbprint of the public key.

### Post-quantum tokens

Tokens signed with ML-DSA carry large signatures: about 3.5K characters for
`ML-DSA-44`, 4.7K for `ML-DSA-65` and 6.5K for `ML-DSA-87`. They do not fit a
cookie, so send them in an `Authorization` header, and check the header size
limits of every proxy between the caller and the service, since many default
to 4 KB or 8 KB.

ML-DSA keys are published as JWKs of type `AKP`, a format that is still an
IETF draft, and some JWKS parsers reject a whole set that contains a key type
they do not know. If verifiers you do not control read the set, set
`tokens.jwks.separatePostQuantum`: `/jwks` then lists only the classical keys
and `/jwks/pq` the ML-DSA ones, and a verifier that wants them fetches the
second URL. `jwkThumbprint(jwk)` from `@krate/auth/tokens` computes the
RFC 7638 `kid` of a key.

## Sealing

`@krate/auth/seal` encrypts a value to a public key, so that a system which
only holds the public half can write data it cannot read back. Create a key
pair once, keep the private key where the reader runs, and give the public key
to the writer:

```typescript
import { generateKemKey, openSealedString, sealTo } from "@krate/auth/seal";
import { pqc } from "@krate/auth/pqc";

const crypto = [pqc()];
const key = await generateKemKey("X-Wing", { crypto });

const sealed = await sealTo({ alg: key.alg, publicKey: key.publicKey }, "the secret", {
  crypto,
  context: "export:42",
});

const plain = await openSealedString({ alg: key.alg, privateKey: key.privateKey }, sealed, {
  crypto,
  context: "export:42",
});
```

`sealTo` takes a string or bytes. `openSealedString` returns a string and
`openSealed` the bytes. Both return `null` for anything that does not open:
a wrong key, a different `context`, a changed byte, or input that is not a
sealed value. They throw only for a mistake you have to fix, namely an
algorithm no provider supplies, or a key of the wrong length. The `context` is
bound into the key derivation, so use a different one for each kind of value
and a value cannot be moved from one place to another.

Use `X-Wing`. It combines ML-KEM-768 with X25519, so the value stays safe even
if one of them turns out to be weak. `ML-KEM-768` and `ML-KEM-1024` are the
plain FIPS 203 choices when a standard algorithm is a requirement, and
ML-KEM-512 is not offered. A sealed value adds about 1.5 KB to the plaintext
with `X-Wing` and `ML-KEM-768`, and about 2.1 KB with `ML-KEM-1024`, plus
four thirds of the plaintext size for the base64url encoding.

The result is a string of the form `kx1.<alg>.<kem ciphertext>.<ciphertext>`
(AES-256-GCM under a key from HKDF-SHA-256). It is a Krate format and not JWE,
because no identifier for ML-KEM in JOSE is final yet, and inventing one would
make a value that looks interoperable and is not.

### Sealing stored OAuth tokens

By default the access, refresh and ID tokens of a linked OAuth account reach
the adapter as plain text. `accounts.sealTokens` encrypts those three columns
before they are stored:

```typescript
import { defineAuth } from "@krate/auth";

export const auth = defineAuth({
  adapter,
  accounts: { sealTokens: true },
});
```

`true` seals with `AUTH_SECRET` (AES-256-GCM), and the old secret keeps
working while it stays in the rotation list. Callbacks and events such as
`signIn`, `jwt` and `linkAccount` still receive the plain values, and only the
adapter sees the sealed ones. Read a stored value back by passing the account
row and the column to `openAccountToken`:

```typescript
const account = await adapter.getAccount?.("42", "github");
const accessToken = await auth.openAccountToken(account, "access_token");
```

`account` is an adapter account row (it needs `provider`, `providerAccountId`
and the token columns), and `field` is `"access_token"`, `"refresh_token"` or
`"id_token"`. It returns `null` for a missing value or a sealed one that does
not open, and returns a value that was never sealed unchanged, so rows written
before you turned the option on keep working. The provider, the provider
account id and the column are all part of what is sealed, so a value copied
into another column or another account's row does not open.

Set `accounts.requireSealed: true` to make `openAccountToken` return `null` for
a value that is not sealed instead of passing plain text through. Turn it on
after existing rows have been re-sealed or re-linked, so nothing unsealed can
be accepted in place of a sealed value.

To keep the web tier from being able to read tokens at all, seal to a public
key. The app that handles sign-ins gets only the public key and can write
tokens it cannot read back, and a separate worker that calls the providers
holds the private key:

```typescript
import { defineAuth } from "@krate/auth";
import { pqc } from "@krate/auth/pqc";

// Web tier: write only.
export const auth = defineAuth({
  adapter,
  crypto: { providers: [pqc()] },
  accounts: { sealTokens: { alg: "X-Wing", publicKey: process.env.TOKEN_SEAL_PUBLIC_KEY! } },
});

// Worker: can read.
export const reader = defineAuth({
  adapter,
  crypto: { providers: [pqc()] },
  accounts: { unsealKey: { alg: "X-Wing", privateKey: process.env.TOKEN_SEAL_PRIVATE_KEY! } },
});
```

Values sealed this way start with `kx1.`. `openAccountToken` on an instance
without `unsealKey` throws an `AuthError` with code `MissingUnsealKey` for
them. The configuration is checked when the instance is resolved: the key
must be well formed, a provider must supply its algorithm, and `unsealKey`
must use the same algorithm as `sealTokens`. The token columns are `TEXT`, which
holds sealed values (an X-Wing sealed 2 KB token is about 4.5 KB of text). If
you wrote your own MySQL tables, do not use a short `VARCHAR` for them.
`accounts` is an option of `defineAuth()` only.

## Browser client

```typescript
import { signIn, signOut, getSession, twoFactor, registerPasskey, signInWithPasskey } from "@krate/auth/client";

await signIn("github", { callbackUrl: "/dashboard" });
await signIn("credentials", { email, password, redirect: false });
await signInWithPasskey();
await registerPasskey({ passkeyName: "Laptop" });

const challenge = await signIn("credentials", { email, password });
if (challenge.twoFactorRequired) await twoFactor.verify(code);

await signOut();
```

`signIn` returns `{ ok, error, url, twoFactorRequired }` and navigates to the
result unless you pass `redirect: false`. The client also exposes
`getSession`, `getCsrfToken`, `getProviders`, `updateSession`,
`twoFactor.{status,setup,enable,disable,regenerateBackupCodes,verify}`,
`listPasskeys`, `deletePasskey` and `isPasskeySupported`. Call
`configureAuthClient({ basePath })` if you changed the mount path.

## Endpoints

| Method and path | Purpose |
|-----------------|---------|
| `GET /providers` | Configured providers |
| `GET /csrf` | CSRF token, also sets its cookie |
| `GET /session`, `POST /session` | Read the session, or update it with `{ data }` |
| `GET /signin`, `POST /signin/:provider` | Sign-in page, or start an OAuth or email sign-in |
| `GET /callback/:provider` | OAuth and magic link return |
| `POST /callback/credentials` | Credentials sign-in |
| `GET /signout`, `POST /signout` | Confirmation page, or sign out |
| `GET /error`, `GET /verify-request` | Built-in status pages |
| `/2fa/*`, `/passkey/*` | See above |

All paths are relative to `basePath`. Requests that send a JSON body, an
`Accept: application/json` header or `X-Auth-Return-Redirect: 1` get JSON
(`{ url }` instead of a redirect, `{ error }` instead of an error page).

## Security notes

- Every state-changing request needs the CSRF token (cookie plus matching
  field or `X-CSRF-Token` header) and, when an `Origin` header is present, a
  same-origin value.
- Callback URLs must be relative or on the app's own origin (or listed in
  `redirects.allowed`). Anything else falls back to the home page.
- Sign-in, verification and ceremony endpoints are rate limited. Several
  instances share a limit only through Redis, see [Rate limits](#rate-limits).
- In production, set `AUTH_URL` or `trustHost`. Without one the handler
  refuses to guess its own origin.
- Cookies are `HttpOnly`, `SameSite=Lax`, and use the `__Secure-` and
  `__Host-` prefixes on https.
- Session and state tokens are encrypted, bound to the cookie they belong to,
  and rejected after `maxAge`. List more than one secret in code to rotate.

### Typing extra session fields

`session.user` has the fields above plus anything else (an index signature), so
extra fields type-check as `unknown`. To give them real types, augment
`SessionUserExtensions` (and `UserExtensions` for the `User` your callbacks
receive) in a `.d.ts` file your tsconfig includes:

```typescript
// src/types/krate-auth.d.ts
import type { Role } from "./roles";

declare module "@krate/auth" {
  interface SessionUserExtensions {
    role: Role;
    credits: number;
    comingSoonAccess?: boolean;
  }
}
```

A field declared there replaces the built-in field of the same name, so
`role: Role` narrows the default `string | null | undefined`. Without an
augmentation the interfaces are empty and the types are exactly the ones in the
table above. `DefaultSession` is the session shape before augmentation
(`{ user?: ...; expires: string }`), the name Auth.js uses, so code that imports
it from `next-auth` keeps compiling after the port. Claims on the JWT token need
no declaration: `token` accepts any field.

## Coming from NextAuth

| NextAuth | Krate |
|----------|-------|
| `NextAuth({ ... })` in `auth.ts` | `defineAuth({ ... })`, with data options in `krate.config.ts` |
| `export const { handlers, auth, signIn, signOut } = NextAuth(...)` | The same line with `defineAuth(...)`: `handlers`, `auth()`, `signIn()` and `signOut()` keep their names and work in server components, actions and route handlers. `defineAuth` also takes a function that returns the options, evaluated on first use |
| `next-auth/providers/discord` | `discord` from `@krate/auth`. A provider listed without being called (`providers: [GitHub]`) works as in Auth.js |
| `next-auth/react` | `@krate/auth/client`: `signIn`, `signOut`, `getSession`, `getCsrfToken`, `getProviders`. `useSession` and `SessionProvider` have no equivalent |
| `app/api/auth/[...nextauth]/route.ts` | `src/api/auth/[...all].ts` |
| `middleware.ts` with `export { auth as middleware }`, `export default auth` or `export default NextAuth(authConfig).auth` | `auth.middleware` (also on a destructured `auth`) or `defineAuth(authConfig).middleware`: it runs the `authorized` callback, which receives `request.nextUrl` as in Auth.js. Returning `false` redirects to `pages.signIn` (never the sign-in page itself) |
| `export default auth((req) => { ... })` | Works unchanged: the `authorized` callback runs first (a `Response` it returns answers the request), then the handler with the session on `req.auth` |
| `AuthError` from `next-auth`, `error.type === "CredentialsSignin"` | `AuthError` from `@krate/auth`: `error.type` and `error.code` both hold the error name. A failed server-side `signIn("credentials", formData)` throws it |
| Split config (`auth.config.ts` shared by `auth.ts` and the middleware) | Supported. `cookies.prefix` must be the same for every instance, so the migrator adds it to the shared config object |
| `@auth/drizzle-adapter` | `DrizzleAdapter(db, createSqliteSchema())` |
| `AUTH_SECRET`, `AUTH_GITHUB_ID` | The same names |
| `callbacks`, `events`, `pages`, `session` | The same shapes |
| Auth.js cookie names (`authjs.session-token`, `__Secure-authjs.session-token`, `__Host-authjs.csrf-token`, `authjs.callback-url`, `authjs.pkce.code_verifier`, `authjs.state`) | `cookies: { prefix: "authjs" }` produces exactly these names. Without it the prefix is `krate-auth` |
| `cookies: { sessionToken: { name } }` per-cookie overrides, `theme`, `useSecureCookies` | Not supported. Use `cookies.prefix` and `cookies.secure` |
| Discord `issuer: "https://discord.com"` | Supported: Discord stays plain OAuth and the RFC 9207 `iss` callback parameter is checked against the issuer when both are present |

`krate migrate nextjs` does this port for you, including the
`declare module 'next-auth'` augmentation (it becomes the file above), see
[Migrating from Next.js](/docs/guides/migrating-from-nextjs/). Keep
`@auth/drizzle-adapter` when your tables already exist: it implements the
`Adapter` interface `defineAuth` expects (its types mark the user and account
methods optional, so `adapter` accepts that shape), and with `cookies.prefix: "authjs"`
existing database sessions keep working.

Differences to know: with the JWT strategy the session token is an encrypted
JWT like NextAuth's, but not byte-compatible, so existing JWT sessions end when
you switch. The
database tables are named like the Auth.js ones with `authenticators`
for passkeys and `twoFactors` added, and `users` gains `role` and
`twoFactorEnabled`.
