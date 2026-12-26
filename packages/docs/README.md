# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/docs

The Krate docs as Markdown files, for coding agents that read from disk.

[![npm](https://img.shields.io/npm/v/@krate/docs?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/docs) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[MCP server, the other way](https://krate.js.org/docs/features/mcp/)

## Install

```sh
npm install -D @krate/docs
```

Install the same version as `@krate/core`, so the docs match your compiler. Nothing else depends on it.

## What is in it

In `node_modules/@krate/docs/`:

| File | What it is |
|---|---|
| `INDEX.md` | Every page with its title and description. Start here |
| `llms.txt` | The same list in the `llms.txt` format |
| `docs/` | The pages, in the folders of [krate.js.org/docs](https://krate.js.org/docs/) |

The package is made at release time from `packages/web/src/content/docs`.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
