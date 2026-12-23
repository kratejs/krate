# @krate/tsconfig

The TypeScript settings a [Krate](https://krate.js.org) app needs, so fixes to
them arrive with an update instead of a manual edit.

```sh
npm install -D @krate/tsconfig
```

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

It sets `jsx`, `jsxImportSource`, `module`, `moduleResolution`, `strict` and the
`@krate/ts-plugin` editor plugin. `paths` and `include` stay in your own file
because TypeScript resolves them from the file they are written in. Options you
set yourself override the shared ones.
