# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/tsconfig

The TypeScript settings of a Krate app, kept up to date by an npm update.

[![npm](https://img.shields.io/npm/v/@krate/tsconfig?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/tsconfig) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[TypeScript setup](https://krate.js.org/docs/guides/typescript-setup/)

## Install

```sh
npm install -D @krate/tsconfig
```

New projects have it already.

## Example

```json
{
  "extends": "@krate/tsconfig",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": { "@/*": ["./src/*"] }
  },
  "include": ["src", ".krate/types"]
}
```

It sets `jsx`, `jsxImportSource`, `module`, `moduleResolution`, `strict` and the editor plugin
`@krate/ts-plugin`. Your own options win. `paths` and `include` stay in your file, because TypeScript
reads them relative to the file they are in.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
