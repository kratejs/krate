# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> create-krate-docs

Starts a documentation site that looks like krate.js.org.

[![npm](https://img.shields.io/npm/v/create-krate-docs?color=c2410c&label=npm)](https://www.npmjs.com/package/create-krate-docs) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Customizing docs](https://krate.js.org/docs/guides/customizing-docs/) · [Search](https://krate.js.org/docs/features/search/)

## Start

```sh
npm create krate-docs@latest my-docs
cd my-docs
npm run dev
```

`pnpm create krate-docs` and `bun create krate-docs` work too. The site has a sidebar, a table of
contents, search, and a light and dark mode.

## Write a page

Add a Markdown file to `src/content/docs/`, and it is a page. `title` and `order` place it in the
sidebar:

```md
---
title: My Page
order: 2
---

# My Page
```

## Options

| Option          | Description                              |
| --------------- | ---------------------------------------- |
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

Run without a project directory to be prompted for a name. Without a
`--use-*` flag the package manager is taken from the command that launched the
CLI (pnpm, yarn or bun), and falls back to npm.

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
<summary><b>Every file of a new site</b></summary>

- `krate.config.ts` - the `docs()` plugin (search, social links), `sitemap()`,
  Markdown options and site metadata
- `package.json` - `dev`, `build`, `serve`, `check` and `typecheck` scripts
- `tsconfig.json` - TypeScript configuration
- `src/pages/` - home, `_layout`, and 404 pages
- `src/content/docs/` - Markdown/MDX content: a welcome page, getting
  started, configuration and a `guides/` section (add files here to create
  pages)
- `src/styles/site.css` - styles for the site chrome around the docs
- `public/` - favicon, `robots.txt` and the Inter and JetBrains Mono fonts
- `.vscode/` - `settings.json` loads the TypeScript plugin that knows `@server` and the other tier decorators, and offers the workspace's TypeScript; `extensions.json` lists the extensions that fit
- `.env.example` - the variables the site reads; copy it to `.env`, which git ignores
- `README.md` - with the commands of the package manager you chose
- `AGENTS.md` - guidance for AI agents and contributors working in the site
- `CLAUDE.md` - imports `AGENTS.md` so Claude Code reads the same guidance

</details>

## Another look

The theme is [`@krate/base-docs-theme`](https://www.npmjs.com/package/@krate/base-docs-theme).
[`@krate/simple-docs-theme`](https://www.npmjs.com/package/@krate/simple-docs-theme) sends no JavaScript.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
