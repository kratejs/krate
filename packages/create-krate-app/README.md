# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> create-krate-app

Starts a new Krate app.

[![npm](https://img.shields.io/npm/v/create-krate-app?color=c2410c&label=npm)](https://www.npmjs.com/package/create-krate-app) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Getting started](https://krate.js.org/docs/getting-started/)

## Start

```sh
npm create krate-app@latest my-app
cd my-app
npm run dev
```

It asks which starter you want, whether to use Tailwind, and what to add. `pnpm create krate-app` and
`bun create krate-app` work too.

## Starters

| `--template` | What you get |
|---|---|
| `react` (default) | A small site written with React hooks |
| `krate` | The same site written with Krate signals |
| `dashboard` | Sign-in, a sidebar, a chart, a table with search and pages, and checked forms |

<details>
<summary><b>More about the dashboard</b></summary>

`--template dashboard` is a small app to start an internal tool or a product's back
office from: sign-in, a sidebar, an overview with figures and a chart, a table with
search, sorting and pages, forms checked on the server, deleting with undo, and a
light and dark theme. It is written like the `react` starter, with
[`@krate/components`](https://krate.js.org/docs/reference/component-library/) and
[`@krate/auth`](https://krate.js.org/docs/features/authentication/).

```sh
npx create-krate-app@latest my-app --template dashboard
```

It runs without any service. The scaffolder makes a password and a secret for this
project and writes them to `.env`, which git ignores; sign in with `ADMIN_EMAIL` and
`ADMIN_PASSWORD` from there. Customers are kept in a JSON file. `--with drizzle` keeps
them in a database instead: run `npm run db:push`, then put the sample customers in
from Settings. The project's README says how to add sign-in providers and deploy.

</details>

## Add-ons

```sh
npx create-krate-app@latest my-app --with auth,drizzle   # a new project
cd existing-app && npx create-krate-app@latest add vitest # an existing one
```

| Add-on | What it adds |
| --- | --- |
| `auth` | Sign-in with [`@krate/auth`](https://krate.js.org/docs/features/authentication/): `src/auth.ts` with the GitHub provider, its API route, and `/account`, a page rendered on the server that shows who is signed in |
| `drizzle` | A SQLite database (a local file, or Turso) with [Drizzle](https://orm.drizzle.team): `src/db`, an example table and `/api/notes`, `drizzle.config.ts` and `db:*` scripts |
| `vitest` | `vitest.config.ts`, an example test, and the `test` and `test:watch` scripts |

<details>
<summary><b>How add-ons behave</b></summary>

They combine: with both `auth` and `drizzle`, users and sessions are kept in the
database. A new project also gets the variables in `.env.example` and a `.env`
with a random `AUTH_SECRET`.

`add` works in the folder of an existing Krate project. It writes new files and
adds missing dependencies and scripts to `package.json`, then installs with the
package manager of your lockfile. It never overwrites a file: one that exists is
left alone, and what is left to do is printed (the add-on's version of that file,
variables for `.env`, lines for `.gitignore`).

</details>

## Options

| Option          | Description                              |
| --------------- | ---------------------------------------- |
| `-t`, `--template <name>` | Starter template: `react` (default), `krate` or `dashboard` |
| `--tailwind` / `--no-tailwind` | Set up [Tailwind CSS](https://krate.js.org/docs/core-concepts/styling/#tailwind-css) with a theme and base styles, or plain CSS (the default) |
| `--with <add-ons>` | [Add-ons](#add-ons), separated by commas: `auth`, `drizzle`, `vitest` (default: none) |
| `--ci`          | Add a GitHub Actions workflow (typecheck, build, `krate check`) |
| `-y`, `--yes`   | Ask nothing: take the default of every option not given |
| `--use-npm`     | Install dependencies with npm            |
| `--use-pnpm`    | Install dependencies with pnpm           |
| `--use-yarn`    | Install dependencies with yarn           |
| `--use-bun`     | Install dependencies with bun            |
| `--skip-install`| Skip dependency installation (alias: `--no-install`) |
| `--git`         | Create a git repository and commit (the default; never inside an existing one) |
| `--no-git`      | Do not create a git repository           |
| `-h, --help`    | Show help                                |
| `-v, --version` | Show the CLI version                     |

<details>
<summary><b>What it asks, and folders that are not empty</b></summary>

In a terminal, the CLI asks for what you did not pass: the name, the starter
("React (recommended)", "Krate signals" or "Dashboard"), whether to use Tailwind, and the add-ons. Without a
terminal, in CI (`CI` is set) and with `--yes` it asks nothing and takes the
defaults, so every answer has a flag. Without a
`--use-*` flag the package manager is taken from the command that launched the
CLI (pnpm, yarn or bun), and falls back to npm. The package name and
display name are derived from the directory name.

The folder may already hold what a new repository has: `.git`, `README*`,
`LICENSE*`, `.gitignore`, `.gitattributes`, `.github`, `.vscode`, `.idea` and
`.DS_Store`. Your README is kept and the missing lines are added to your
`.gitignore`. When any other file would be overwritten, or the folder holds
anything else, the CLI names it and changes nothing. Use `.` for the current
folder.

A new project gets a git repository with a first commit, unless the folder
already is inside a repository or a worktree: then nothing is created or
committed. When the first commit fails (git has no name and email, or a hook
refuses it), the project is still complete and the CLI prints what to run.

</details>

<details>
<summary><b>Every file of a new project</b></summary>

- `krate.config.ts` - Krate configuration
- `tsconfig.json` - extends `@krate/tsconfig`, with `@/*` path aliases
- `package.json` - `dev`, `build`, `serve`, `check` and `typecheck` scripts, with
  `@krate/core`, `@krate/runtime`, `@krate/components`, `@krate/ts-plugin` and `@krate/tsconfig`
  (plus `@types/react` in the `react` template)
- `src/pages/` - file-based routes (`index.tsx`, `about.tsx`), a `_layout.tsx`
  shell and a `404.tsx` page
- `src/components/` - a `Counter` example with CSS Modules: `useState` and
  `className` in the `react` template, `createSignal` and `class` in the `krate` template
- `src/krate-react.d.ts` - (`react` template) bridges `@types/react` and Krate's JSX types so `npm run typecheck` passes
- `src/styles/global.css` - global styles, imported by the layout; with `--tailwind`, the
  theme (`@theme`), base styles and the starter's classes in cascade layers
- `public/` - static assets (favicon, `robots.txt`)
- `.vscode/` - `settings.json` loads the TypeScript plugin that knows `@server` and the other tier decorators, and offers the workspace's TypeScript; `extensions.json` lists the extensions that fit
- `.env.example` - the variables the app reads; copy it to `.env`, which git ignores
- `README.md` - with the commands of the package manager you chose
- `AGENTS.md` - guidance for AI agents and contributors working in the app
- `CLAUDE.md` - imports `AGENTS.md` so Claude Code reads the same guidance

</details>

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
