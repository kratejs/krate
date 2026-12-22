# create-krate-app

Scaffold a new [Krate](https://github.com/kratejs/krate) app in seconds.

```bash
npm create krate-app@latest my-app
# or
npx create-krate-app@latest my-app
```

You can also use `pnpm`, `yarn`, or `bun`:

```bash
pnpm create krate-app my-app
bun create krate-app my-app
```

## Usage

```
create-krate-app [project-directory] [options]
```

| Option          | Description                              |
| --------------- | ---------------------------------------- |
| `-t`, `--template <name>` | Starter template: `react` (default) or `krate` |
| `--tailwind` / `--no-tailwind` | Set up [Tailwind CSS](https://krate.js.org/docs/core-concepts/styling/#tailwind-css) with a theme and base styles, or plain CSS (the default) |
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

In a terminal, the CLI asks for what you did not pass: the name, the starter
("React (recommended)" or "Krate signals") and whether to use Tailwind. Without a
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

Then:

```bash
cd my-app
npm run dev      # dev server on http://localhost:3000
```

## What you get

A ready-to-run Krate project:

- `krate.config.ts` - Krate configuration
- `tsconfig.json` - TypeScript config with `@/*` path aliases
- `package.json` - `dev`, `build`, `serve`, `check` and `typecheck` scripts, with
  `@krate/core`, `@krate/runtime`, `@krate/components` and `@krate/ts-plugin`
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

## Docs

- [Getting started](https://krate.js.org/docs/getting-started/)
- [CLI reference](https://krate.js.org/docs/cli/)
- [Configuration](https://krate.js.org/docs/configuration/)

## License

Apache-2.0
