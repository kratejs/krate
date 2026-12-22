# create-krate-docs

Scaffold a new [Krate](https://github.com/kratejs/krate) documentation site in
seconds. Ships with the same look and feel as the official
[krate.js.org](https://krate.js.org) docs - sidebar, table of contents,
breadcrumbs, prev/next navigation, dark/light theme, and full-text search.

```bash
npm create krate-docs@latest my-docs
# or
npx create-krate-docs@latest my-docs
```

Also works with `pnpm`, `yarn`, and `bun`:

```bash
pnpm create krate-docs my-docs
bun create krate-docs my-docs
```

## Usage

```
create-krate-docs [project-directory] [options]
```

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

Then:

```bash
cd my-docs
npm run dev      # dev server on http://localhost:3000
```

## What you get

A ready-to-run Krate docs site, powered by the `docs` plugin:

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

The docs shell (sidebar, table of contents, breadcrumbs, prev/next, theme
toggle) comes from `@krate/base-docs-theme` via `theme: baseDocsTheme()`. See
that package's README for its options, and swap in
`@krate/simple-docs-theme` for a zero-JS shell.

## Writing docs

Add a Markdown file under `src/content/docs/` and it becomes a page automatically.
Frontmatter `title` and `order` control the sidebar label and ordering:

```md
---
title: My Page
order: 2
---

# My Page
```

## Docs

- [Customizing docs](https://krate.js.org/docs/guides/customizing-docs/)
- [Search](https://krate.js.org/docs/features/search/)
- [Getting started](https://krate.js.org/docs/getting-started/)

## License

Apache-2.0
