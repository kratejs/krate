# @krate/core

The Krate CLI and Go-native compiler, distributed on npm.

`@krate/core` installs the `krate` command: a small Node wrapper that finds and
runs the compiler binary for your platform. It also exports the typed config
helpers used in `krate.config.ts`. Use it to build, serve and check a Krate
site; most people install it through a scaffolded project.

## Install

```sh
npm install -D @krate/core
# or globally
npm install -g @krate/core
```

Requires Node 20 or newer to run the wrapper. The compiler itself is a Go
binary and needs no Node toolchain for core compilation. The binary comes from
a per-platform package that npm installs as an optional dependency:
`@krate/core-darwin-arm64`, `-darwin-x64`, `-linux-arm64`, `-linux-x64`,
`-linux-x64-musl`, `-win32-arm64` and `-win32-x64`. Set `KRATE_BINARY` to use
a binary at another path.

## Usage

```sh
npx create-krate-app@latest my-app     # application
npx create-krate-docs@latest my-docs   # documentation site

cd my-app
krate dev      # dev server with hot reload
krate build    # production build into dist/
krate start    # serve the existing build
```

```ts
// krate.config.ts
import { defineConfig, sitemap } from "@krate/core";

export default defineConfig({
  outDir: "dist",
  plugins: [sitemap({ baseUrl: "https://example.com" })],
});
```

## Commands

`krate` or `krate help` prints the canonical list; `krate <command> --help`
prints one command's usage. The npm wrapper only adds `init` and passes everything
else to the compiler.

| Command | Purpose |
|---|---|
| `build`, `dev`, `serve`, `start` | Production build, dev server, build then serve, serve an existing build |
| `init` (alias `create`) | Scaffold a new project through `create-krate-app` |
| `types`, `typecheck` | Generate route/content declarations; generate them and run `tsc` |
| `check`, `fix`, `migrate` | Quality gates, safe source fixes, framework migrations |
| `inspect`, `config`, `doctor`, `info`, `explain` | Inspect the site model, resolved config, toolchain and diagnostic codes |
| `deploy`, `clean`, `upgrade` | Write host adapter files, remove build output, upgrade `@krate/*` packages |
| `go:init`, `plugin add <pkg>` | Go component tooling, install a plugin |
| `mcp` | MCP server for editors and agents |
| `native` | Desktop target (Labs) |
| `version` | Print the version |

Common flags: `--config <path>`, `--out-dir <path>`, `--watch`, `--verbose`.

## Exports

From `@krate/core`: `defineConfig`, `defineContent`, the built-in plugin
helpers `docs`, `sitemap`, `feed`, `robots` and `llms`, and the config types
(`KrateConfig` and the types of its sections). Plugin authoring types live in
[`@krate/plugin`](../plugin).

## Docs

- [Getting started](https://krate.js.org/docs/getting-started/)
- [CLI reference](https://krate.js.org/docs/cli/)
- [Configuration](https://krate.js.org/docs/configuration/) and the [config reference](https://krate.js.org/docs/reference/config/)
- [Deployment](https://krate.js.org/docs/guides/deployment/)
- [Upgrading](https://krate.js.org/docs/guides/upgrading/)
- [MCP server](https://krate.js.org/docs/features/mcp/)

## License

Apache-2.0
