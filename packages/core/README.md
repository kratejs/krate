# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/core

The `krate` command, and typed config for `krate.config.ts`.

[![npm](https://img.shields.io/npm/v/@krate/core?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/core) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Getting started](https://krate.js.org/docs/getting-started/) · [CLI reference](https://krate.js.org/docs/cli/) · [Config reference](https://krate.js.org/docs/reference/config/) · [Upgrading](https://krate.js.org/docs/guides/upgrading/)

## Install

New project:

```sh
npm create krate-app@latest my-app     # an app
npm create krate-docs@latest my-docs   # a documentation site
```

In a project you have:

```sh
npm install -D @krate/core
```

Needs Node 20 or newer to start the command. The compiler itself is a native program.

## Example

```ts
// krate.config.ts
import { defineConfig, sitemap } from "@krate/core";

export default defineConfig({
  outDir: "dist",
  plugins: [sitemap({ baseUrl: "https://example.com" })],
});
```

`@krate/core` also exports `defineContent`, the plugins `docs`, `feed`, `robots` and `llms`,
and the config types. To write a plugin, see
[`@krate/plugin`](https://www.npmjs.com/package/@krate/plugin).

## Commands

| Command | What it does |
|---|---|
| `krate dev` | Dev server with hot reload |
| `krate build` | Production build into `dist/` |
| `krate serve` | Build, then serve the result |
| `krate start` | Serve the build that is there |
| `krate check` | Check accessibility, SEO and page size |
| `krate typecheck` | Generate types and run `tsc` |
| `krate migrate nextjs` | Plan a move from Next.js. `--apply` does it |
| `krate deploy --target <name>` | Write the files a host needs |
| `krate doctor` | Say what is wrong with the project or machine |

<details>
<summary><b>Every other command</b></summary>

| Command | What it does |
|---|---|
| `init` (or `create`) | Create a project with `create-krate-app` |
| `types` | Generate the route and content types only |
| `fix` | Safe source fixes. Shows them unless you add `--apply` |
| `inspect`, `config` | Print the compiled site, or the resolved config |
| `info`, `explain <code>` | A report for bug reports, and what a diagnostic code means |
| `clean`, `upgrade` | Remove build output and cache, update the `@krate/*` packages |
| `plugin add <pkg>` | Install a plugin |
| `go:init` | Set up Go modules so that editors resolve Go API routes |
| `mcp` | The MCP server for editors and AI agents |
| `native` | Desktop apps (Labs) |

`krate <command> --help` lists the flags of a command.

</details>

<details>
<summary><b>Platforms, and your own binary</b></summary>

npm installs the program of your platform as an optional dependency: Linux x64, ARM64 and
Alpine x64, macOS on Intel and Apple silicon, Windows x64 and ARM64. If you install with
`--omit=optional` it is missing. `KRATE_BINARY` points to a binary somewhere else.

</details>

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
