---
title: Creating Plugins
description: Write JavaScript or TypeScript plugins for Krate.
order: 6
badge:
  text: Beta
  variant: beta
---

# Creating Plugins

Krate has a plugin interface with **9 hooks**. A plugin is a JavaScript or
TypeScript module that runs in the engine inside Krate, Opon.

## The 9 hooks

| Hook | When | Mutable context |
|------|------|-----------------|
| `BeforeBuild` | Once, before any pages are compiled | Files, GeneratedPages, Routes |
| `AfterParse` | After a page's source parses | Program (full AST), page |
| `AfterMarkdownParse` | After markdown/MDX renders to HTML | HTML, Title, Route |
| `AfterRender` | After a page renders, before layout wrap | HTML, HeadHTML, RawCSS, MetaTags |
| `GenerateRoutes` | After `BeforeBuild` | Routes (virtual pages) |
| `AfterPage` | After a page is fully built | HTML, OutName |
| `AfterBuild` | Once, after every page is built | Pages, CSS |
| `ServeRequest` | Request time, before a page is served | Action, NewURL, Status, Body, Headers |
| `ServeResponse` | Request time, after a non-streaming response is buffered | Status, Headers, Body |

Build hooks (`BeforeBuild`..`AfterBuild`) run during `krate build`. The two
serve hooks run inside the dev server (`krate dev`) at request time - the
same interceptor pipeline as middleware.

Serve hooks are **non-streaming only**: `ServeResponse` runs on buffered
responses; a streaming response (signalled by a `Flush()`) passes through
unchanged.

## JavaScript plugins (Opon)

A community plugin is a plain JS/TS module executed inside Krate's embedded
Opon runtime - no subprocess. It lives in local project code and is wired in
from `krate.config.ts`. Modules may be `.js`, `.mjs`, `.cjs`, or TypeScript
`.ts`/`.tsx` - esbuild transpiles TS before the bundle runs in Opon, and a
plugin *directory* resolves `index.ts` as its entry point just like `index.js`:

```ts
import demoPlugin from './plugins/krate-plugin-demo';
export default {
  plugins: [demoPlugin({ greeting: 'Hi' })],
};
```

```ts
// plugins/krate-plugin-demo/index.ts
import { definePlugin, definePluginHooks } from '@krate/plugin';
import type { Krate, PluginOutput } from '@krate/plugin';

interface DemoOptions {
  greeting?: string;
}

export const hooks = definePluginHooks<DemoOptions>({
  BeforeBuild(ctx, options, krate: Krate): PluginOutput {
    krate.log('greeting =', options.greeting);
    return { files: [{ path: 'demo-notice.txt', content: 'hi' }] };
  },
  AfterRender(ctx, options, krate: Krate): PluginOutput {
    return {
      html: '<b>' + ctx.html,
      headHTML: '<meta name=generator content=demo>',
      rawCSS: '.demo{}',
    };
  },
  // A serve hook mutates the incoming request or outgoing buffered response.
  ServeRequest(ctx) {
    if (ctx.path === '/__demo') {
      return { action: 'respond', status: 200, body: 'hello', headers: {} };
    }
    return { action: 'continue' };
  },
  ServeResponse(ctx) {
    return { body: ctx.body + '<!-- served -->', headers: { ...ctx.headers, 'x-demo': '1' } };
  },
});

export default function demoPlugin(options: DemoOptions = {}) {
  return definePlugin({
    name: 'demo',
    order: 10,
    module: typeof import.meta !== 'undefined' && import.meta.url ? import.meta.url : '',
    options,
  });
}
```

- **`@krate/plugin`** - import the SDK package for typed contexts, outputs, and
  descriptors. `definePluginHooks` type-checks every hook's `ctx`; `definePlugin`
  types the factory's descriptor; `Krate` types the richer build context. The
  helpers are compile-time only and erase to nothing when the plugin is bundled
  for Opon, so plain `.js` plugins keep working without the package.
- **Signature** - every hook receives `(ctx, options, krate)`: `ctx` is the
  JSON-serialized context (lowercase fields like `ctx.html`, `ctx.page`,
  `ctx.outName`, `ctx.headHTML`, `ctx.rawCSS`), `options` is the per-plugin
  options object, and `krate` is the build context
  `{ root, projectRoot, outDir, pagesDir, config, dev, devMode, pages, version }`
  plus the capability methods below.
- **`krate` capabilities** - a plugin should not need raw `fs` guesswork or a
  hand-rolled `node_modules` walk. The host exposes:
  - `krate.resolveFile(spec)` -> absolute path. Bare specifiers (`"pkg"`,
    `"@scope/pkg/sub/file.css"`) resolve through `node_modules` walking up from
    the project root; relative paths resolve against the root.
  - `krate.readFile(spec)` -> string (resolved exactly like `resolveFile`).
  - `krate.emitFile(path, content)` -> append a file to the build output
    (outDir-relative; convenience over returning `{ files: [...] }`).
  - `krate.writeFileToRoot(rel, content)` -> write project-root-relative static
    assets (for example `public/logo.svg`) - distinct from `emitFile`.
  - `krate.injectHead(html)` / `krate.injectCSS(css)` -> ergonomics over returning
    `headHTML` / `rawCSS`.
  Every path is anchored to the project root and traversal outside it is
  rejected.
- **Logging** - `krate.warn(...)` always writes a prefixed warning to stderr;
  `krate.log(...)` is diagnostic output shown only under `krate build --verbose`
  (which additionally prints a per-hook trace of plugin, hook, and duration).
  Plain `console.*` output is prefixed with `[plugin:<name>]`. To type the
  `options` argument, pass your options type to the generic:
  `definePluginHooks<MyOptions>({ ... })`.
- **Return value** - hooks return `{ files, routes, generatedPages, html,
  headHTML, rawCSS, scripts, metaTags, data }` (all optional; may be a
  Promise). `files` are written to the output dir, `routes` become static HTML
  pages, `generatedPages` enter the normal page pipeline, and `html` /
  `headHTML` / `rawCSS` / `scripts` / `metaTags` mutate the build.
- **Coverage** - every page runs the full hook chain, including pages generated
  from `generateStaticParams`: `AfterParse` and `AfterRender` (and
  `AfterMarkdownParse` for `.md`/`.mdx`) run for dynamic-param pages exactly as
  they do for regular pages.
- **Serve hooks** - `ServeRequest` returns `{ action }` where `action` is
  `'continue'` (default), `'rewrite'` (with `newURL`), or `'respond'` (with
  `status`/`headers`/`body`). `ServeResponse` returns `{ status, headers,
  body }`; return only the fields you want to change. Async serve hooks are
  rejected - they must be synchronous.
- **Capabilities** - bundled plugins can use `import fs from 'fs'` and `import
  path from 'path'` (polyfilled), plus Web API polyfills (`fetch`, `URL`,
  `Headers`, `Response`, `TextEncoder`, timers, `process.env`). Non-relative
  third-party imports are left external and unavailable.

### AST editing in JavaScript

At `AfterParse`, `ctx.program` is the **kind-tagged AST document** (the same
`astjson` encoding the Go SDK uses) - a fully traversable JSON tree where every
node has a `kind` discriminator plus lowercase-cased fields (position is
`{ line, col }`). Mutate it and return it as `ast`:

```javascript
import { ASTTypes } from '@krate/plugin';

export const hooks = {
  AfterParse(ctx, options, krate) {
    // Depth-first search for a JSX text node.
    const walk = (node) => {
      if (!node || typeof node !== 'object') return null;
      if (node.kind === ASTTypes.JSXText && node.value === 'GO-PLUGIN') return node;
      for (const k in node) {
        for (const v of [].concat(node[k])) { const r = walk(v); if (r) return r; }
      }
      return null;
    };
    const el = walk(ctx.program);
    if (el) el.value = 'edited in JS';
    return { ast: ctx.program }; // decode the edited doc back into the build
  },
};
```

- The AST is the exact same shape Go plugins receive - **JS plugins can do
  everything Go plugins can**, just slower (the JSON round-trip climbs per
  page; Go plugins mutate the live tree in-process).
- Import **`ASTTypes`** (plus the `AstNode` / `AstKind` types and the
  `isAstKind(node, kind)` guard) from `@krate/plugin` instead of hard-coding
  `kind` strings: the object mirrors the compiler's node registry, so
  discriminators are typo-proof and autocompleted. `ASTLiteralKinds` /
  `ASTVarKinds` cover `literalKind` / `variableKind` (numeric enums).
- Return **`ast`** (not `program`) as the output key; it is decoded by the host
  into the program Krate renders. Re-encoding and structural edits are supported;
  returning an invalid doc is a build error.

See `examples/plugins/krate-plugin-demo/index.ts` for a complete, type-checked
implementation of every build hook.

## Go plugins

Krate 0.7 does not run Go plugins (`runtime: "go"`). They were deprecated in 0.6. Write the
plugin in JavaScript or TypeScript: it has the same hooks and can edit the syntax tree
too.

## Runtime notes

- **Ordering** - plugins run in `order` sequence (lower first), so a plugin can
  observe the output of earlier plugins.
- **Lifecycle** - plugins run inside `krate build` and `krate dev`; there is no
  process to start or stop.
- **Serve hook scope** - both serve hooks run for non-streaming responses. If a
  handler streams, `ServeResponse` is skipped and the response passes through
  unchanged.
