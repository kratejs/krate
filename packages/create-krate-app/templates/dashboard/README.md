# __PROJECT_DISPLAY_NAME__

A dashboard made with [Krate](https://krate.js.org).

## Start

```bash
npm install
npm run dev        # http://localhost:3000, reloads as you edit
```

| Command | What it does |
| --- | --- |
| `npm run build` | Production build into `dist/` |
| `npm run serve` | Build, then serve the result |
| `npm run check` | Build, then check accessibility, SEO and page size |
| `npm run typecheck` | Generate types and run `tsc` |

Sign in with `ADMIN_EMAIL` and `ADMIN_PASSWORD` from `.env`. The password was made for this project. The
customers are samples; Settings puts them back whenever you like.

## Where things are

| Path | What it is |
| --- | --- |
| `src/pages/index.tsx` | The sign-in page |
| `src/pages/dashboard/` | Everything that needs a session |
| `src/auth.ts` | Sign-in, and which paths need a session |
| `src/actions/` | Server actions: sign in and out, change customers |
| `src/lib/customers.ts` | Where customers are kept |
| `src/lib/customer.ts` | What a customer is, and the checks of the form |
| `src/components/` | Forms, chart, delete button |
| `src/styles/` | Accent colour and classes |

Every page below `/dashboard` needs a session, new ones included. Pages and
server actions call `requireUser()` before they touch data.

## Environment variables

`.env` was made with the project and git ignores it. After cloning, copy
`.env.example` to `.env` and fill in the values:

| Variable | |
| --- | --- |
| `AUTH_SECRET` | Encrypts sessions: `node -p "require('crypto').randomBytes(33).toString('base64url')"` prints one |
| `AUTH_URL` | The address of the site |
| `ADMIN_EMAIL`, `ADMIN_PASSWORD` | The local account. Without them nobody can use it |
| `DATA_FILE` | Where customers are kept, `data/customers.json` by default |

## Sign-in

`src/auth.ts` has one local account, so the project works without a service. To
let people sign in with GitHub, create an OAuth app with the callback URL
`http://localhost:3000/api/auth/callback/github`, put its id and secret in `.env`
as `AUTH_GITHUB_ID` and `AUTH_GITHUB_SECRET`, and add the provider:

```ts
import { credentials, defineAuth, github } from "@krate/auth";

export const auth = defineAuth({
  providers: [localAccount, github],
  callbacks: {
    // Anyone has a GitHub account: say who may come in.
    signIn: ({ user }) => user.email === process.env.ADMIN_EMAIL,
  },
  // ...
});
```

Then link to it from `src/pages/index.tsx`:

```tsx
<form action={async () => { "use server"; await auth.signIn("github", { redirectTo: "/dashboard" }); }}>
  <button>Sign in with GitHub</button>
</form>
```

The [authentication guide](https://krate.js.org/docs/features/authentication/)
lists the other providers, passkeys and two-factor sign-in.

## Data

Customers are in a JSON file that one server reads and writes. For more than one
server, or a host without a disk, use a database: write the functions of
`src/lib/customers.ts` again, and nothing else has to change. A project created
with `--template dashboard --with drizzle` has them written for SQLite and Turso.

## Put it online

```bash
npx krate deploy --target node
node dist/.krate/server/server.mjs
```

Set the variables above in the environment of the server, with an `AUTH_SECRET` and
a password of its own, and keep `data/` on a disk that survives a new release. The
[deployment guide](https://krate.js.org/docs/guides/deployment/) has the other
targets.

## Learn more

[Docs](https://krate.js.org/docs/) · [Sign-in](https://krate.js.org/docs/features/authentication/) · [Troubleshooting](https://krate.js.org/docs/guides/troubleshooting/)
