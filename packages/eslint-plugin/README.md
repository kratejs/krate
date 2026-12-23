# @krate/eslint-plugin

ESLint rules for common mistakes in [Krate](https://krate.js.org) code.

```sh
npm install -D eslint @krate/eslint-plugin
```

```js
import krate from "@krate/eslint-plugin";

export default [krate.configs.recommended];
```

Save that as `eslint.config.js`. TypeScript files also need a parser such as
`typescript-eslint`.

| Rule | What it reports |
| --- | --- |
| `@krate/call-signals` | A signal, memo or resource read without calling it: `count + 1` instead of `count() + 1`. `--fix` adds the call. |
| `@krate/no-signal-mutation` | A value changed in place: `items().push(x)`. Nothing updates until the setter gets a new value. |
| `@krate/no-async-effect` | An `async` function in `createEffect` or `createMemo`, which stops tracking at the first `await`. |
| `@krate/no-set-in-memo` | A signal set while a memo computes. |

The rules only look at functions imported from `@krate/runtime`. Passing a
getter to a component or a function is allowed.
