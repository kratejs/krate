---
title: TypeScript Setup
order: 14
description: Configure tsconfig for a Krate app and understand the generated types.
---

# TypeScript Setup

Krate compiles TSX itself with Oxc, but you still get full editor
types via a standard `tsconfig.json` plus generated declarations.

## tsconfig.json

The scaffold extends `@krate/tsconfig`, so a fix to the shared settings arrives
with an update of that package:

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

`paths` and `include` stay in your file because TypeScript resolves them from the
file they are written in, and an option you set yourself wins. Without the
package, these are the essentials:

```json
{
  "compilerOptions": {
    "target": "ES2020",
    "lib": ["ES2020", "DOM", "DOM.Iterable"],
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "jsx": "preserve",
    "jsxImportSource": "@krate/runtime",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "esModuleInterop": true,
    "baseUrl": ".",
    "paths": { "@/*": ["./src/*"] }
  },
  "include": ["src", ".krate/types", "*.d.ts"]
}
```

Notes:

- **`jsx: "preserve"`** - Krate's compiler owns JSX transformation; `tsc` is
  only used to typecheck (hence `noEmit`).
- **`paths`** - `@/*` maps to `src/*`. The compiler reads the same `paths` and
  `baseUrl` from `tsconfig.json` for bundling resolution, so they stay in sync.
  `tsconfig.json` may contain comments and trailing commas, and `extends`
  (a relative path or a package) is followed. Targets in `paths` resolve
  relative to `baseUrl` exactly as `tsc` does, so with `baseUrl: "."` write
  `"@/*": ["./src/*"]`; an import that does not resolve fails the build at the
  import statement. A tsconfig that cannot be parsed is reported as a warning.
  With `baseUrl` set, a bare import that no `paths` entry and no installed
  package satisfies is tried as a path under it (`import Btn from
  "components/Btn"` with `baseUrl: "src"`); an installed package always wins.
  Asset imports through an alias (`import logo from "@/assets/logo.png"`) work
  like relative ones.
- **`include`** must cover `.krate/types` so generated route/content types are
  visible.

## Generated types

`krate types` (or any build) writes:

| File | Provides |
|------|----------|
| `.krate/types/routes.d.ts` | `StaticRoute`, `DynamicRoute`, `Route`, `RouteParams` |
| `.krate/types/content.d.ts` | Typed entries for configured collections |
| `.krate/gen/content.ts` | Build-time content data (`getCollection`) |

Regenerate after adding pages or content:

```sh
krate types
```

For desktop apps, add `"rootDirs": [".", ".krate/native/types"]` under
`compilerOptions` to resolve generated Go and Rust host declarations.

See [Typed Routes & Content](/docs/features/typed-routes/) for usage.

## Global JSX types

`@krate/runtime` provides the global `JSX` namespace (intrinsics, ARIA, SVG
attributes, `Krate.TypedRoutes`). Ensure your `tsconfig` resolves it - either
via `jsxImportSource` above or a `/// <reference types="@krate/runtime" />`
in an ambient `.d.ts`.

`src/krate-env.d.ts` bridges Krate's globals like `Head`, `Link`, `Image`, and
`Icon`. It is generated (by `krate dev`, `krate build` or `krate types`) and
git-ignored by the scaffold, so run `krate types` once after cloning for editors
and `tsc` to see it. The scaffold's `typecheck` script does exactly that:
`krate typecheck`.

## Apps that keep React types

Krate's `JSX.Element` is a DOM `Node`, which React's `ReactNode` does not
accept. An app that keeps `@types/react` (a migrated Next.js app, or one that
shares React-typed components) therefore fails to type-check in either JSX mode:

- `"jsx": "react-jsx"`: the globals `<Link>`, `<Head>` and friends are rejected with
  `TS2786: 'Link' cannot be used as a JSX component`.
- `"jsx": "preserve"` with `"jsxImportSource": "@krate/runtime"` (what
  `krate migrate nextjs` writes): every element is a Krate `Element`, so
  React-typed props such as `children: ReactNode` reject it (`TS2322`).

Import the opt-in bridge once, from any ambient `.d.ts` that your `tsconfig`
includes:

```ts
// src/krate-react.d.ts
import "@krate/runtime/react-types";
```

It makes `JSX.Element` also a `React.ReactElement`, which fixes both modes. It
also lets components that return `ReactNode` (`Suspense`, icon libraries, Radix)
be used as JSX tags, and widens Krate's HTML attribute types (event handlers,
`ref`, `style`, `dangerouslySetInnerHTML`) to React's, so props typed with
`React.ComponentProps<'button'>` can be spread onto an element. `<form action>`
and `<button formAction>` accept a server action function with or without the
bridge. The
rest of `tsconfig.json` stays as above; a migrated app uses:

```json
{
  "compilerOptions": {
    "jsx": "preserve",
    "jsxImportSource": "@krate/runtime",
    "moduleResolution": "bundler",
    "strict": true
  },
  "include": ["src", ".krate/types"]
}
```

`krate migrate nextjs` writes `src/krate-react.d.ts` for you when `package.json`
lists `@types/react`. Apps without React types must not import the bridge.
A hand-written bridge that makes `JSX.Element` extend `ReactElement` can be deleted.

## Typechecking in CI

```sh
krate typecheck
```

Add this after `krate build`. It catches type errors the compiler tolerates
(Krate strips types rather than validating them). It generates the types, then
runs your project's `tsc --noEmit` (the nearest installed `typescript`, or
`@typescript/native-preview` where only that is installed) without the errors `tsc` reports for
[tier decorators](/docs/core-concepts/component-tiers/#tier-decorators). Any other
error fails it, including a misspelled decorator.

## Editor support

Tier decorators are errors to TypeScript, so editors underline them. The scaffold
turns that off with a language service plugin in `tsconfig.json`:

```json
{
  "compilerOptions": {
    "plugins": [{ "name": "@krate/ts-plugin" }]
  }
}
```

For an existing project, install `@krate/ts-plugin` as a dev dependency and add
the entry above. VS Code looks for plugins next to the TypeScript version it
runs, so tell it where your project keeps them in `.vscode/settings.json`:

```json
{
  "js/ts.tsdk.path": "node_modules/typescript/lib",
  "js/ts.tsdk.promptToUseWorkspaceVersion": true,
  "js/ts.tsserver.pluginPaths": ["."]
}
```

The scaffold ships this file, with the older `typescript.*` names of the same
settings for editors that do not know these yet. `pluginPaths` is relative to the
folder you open: in a monorepo, name the app (`["./apps/web"]`). VS Code asks
once whether to use the workspace's TypeScript version; the plugin loads either
way. The native TypeScript server (the TypeScript Go extension, or TypeScript 7)
loads no plugins and underlines the decorators.

Plugins only run in editors, which is why the command line uses `krate typecheck`
instead of `tsc`.

## How Krate compiles TypeScript

The Rust frontend parses TypeScript and JSX with Oxc. The build removes
type annotations and emits JavaScript. Use `import type` for dependencies
that only describe types. Run `krate typecheck` to check types across files.

From your `tsconfig.json`, Krate honours `experimentalDecorators` and
`useDefineForClassFields`. TypeScript syntax errors fail the build with the
original `file:line:col`. Comment directives such as `// @server` still apply.

### Decorators

Decorators on classes and their members work on ordinary classes, in `.js` and
`.jsx` files too. Those always use standard decorators, since
`experimentalDecorators` is a TypeScript option.

A class component is compiled to a function component, so most decorators cannot
apply to it: the build warns with
[KR3011](/docs/reference/diagnostics/#kr3011). Decorators on class components are
only supported for [tiers](/docs/core-concepts/component-tiers/#tier-decorators).

## Strictness

Keep `strict: true`. Krate's generated types assume it. If you need looser
settings during a migration, scope them per-directory rather than globally.
