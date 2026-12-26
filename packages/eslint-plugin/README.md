# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/eslint-plugin

ESLint rules for common mistakes with signals.

[![npm](https://img.shields.io/npm/v/@krate/eslint-plugin?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/eslint-plugin) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Linting](https://krate.js.org/docs/guides/testing/#linting)

## Install

```sh
npm install -D eslint @krate/eslint-plugin
```

## Example

```js
// eslint.config.js
import krate from "@krate/eslint-plugin";

export default [krate.configs.recommended];
```

TypeScript files also need a parser, such as `typescript-eslint`.

## Rules

| Rule | What it reports |
| --- | --- |
| `@krate/call-signals` | A signal, memo or resource read without calling it: `count + 1` instead of `count() + 1`. `--fix` adds the call. |
| `@krate/no-signal-mutation` | A value changed in place: `items().push(x)`. Nothing updates until the setter gets a new value. |
| `@krate/no-async-effect` | An `async` function in `createEffect` or `createMemo`, which stops tracking at the first `await`. |
| `@krate/no-set-in-memo` | A signal set while a memo computes. |

The rules look only at functions imported from `@krate/runtime`. Passing a getter on is fine.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
