# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/ts-plugin

Stops editors from marking `@server` and the other tier decorators as errors.

[![npm](https://img.shields.io/npm/v/@krate/ts-plugin?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/ts-plugin) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[TypeScript setup](https://krate.js.org/docs/guides/typescript-setup/) · [Component tiers](https://krate.js.org/docs/core-concepts/component-tiers/)

## Install

```sh
npm install -D @krate/ts-plugin
```

New projects have it already.

## Set it up

In `tsconfig.json`:

```json
{
  "compilerOptions": {
    "plugins": [{ "name": "@krate/ts-plugin" }]
  }
}
```

And for VS Code, in `.vscode/settings.json`:

```json
{
  "js/ts.tsdk.path": "node_modules/typescript/lib",
  "js/ts.tsdk.promptToUseWorkspaceVersion": true,
  "js/ts.tsserver.pluginPaths": ["."]
}
```

On the command line, use `krate typecheck` instead of `tsc`, which ignores editor plugins.

## When the errors stay

- **A monorepo:** `pluginPaths` is relative to the folder you open. Name the app: `["./apps/web"]`.
- **An older VS Code, or an editor built on one:** the settings are called `typescript.tsdk`,
  `typescript.enablePromptUseWorkspaceTsdk` and `typescript.tsserver.pluginPaths`.
- **The native TypeScript server, or TypeScript 7:** it does not load editor plugins.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
