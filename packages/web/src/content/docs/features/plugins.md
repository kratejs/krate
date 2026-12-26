---
title: Plugin System
description: Extend Krate with JavaScript or TypeScript plugins.
order: 7
---

# Plugin System

Krate's plugin system is one interface with **9 hooks**. Built-in plugins are part of
the compiler; community plugins are JavaScript modules that run in the engine inside
Krate, Opon, with no process of their own.

## Community plugin protocol

Community JS plugins are JavaScript **or TypeScript** modules executed inside
the embedded Opon runtime. The module is bundled with
esbuild (which transpiles `.ts`/`.tsx`) into a self-contained IIFE and Krate calls
its hooks directly. Plugin modules may be plain `.js`, `.mjs`, `.cjs`
or TypeScript `.ts`/`.tsx`; a plugin *directory* resolves its entry point in the
same order (`index.js`, `index.ts`, `plugin.tsx`, ...).

Plugins can be authored with full type-safety via the
**`@krate/plugin`** package, which ships typed hook contexts, outputs, and
descriptors plus compile-time-only helpers (`definePlugin`, `definePluginHooks`). The helpers are erased when the module is bundled, so they
add no runtime cost inside Opon.

```ts
// plugins/my-plugin/index.ts
import { definePlugin, definePluginHooks } from "@krate/plugin";
import type { Krate, PluginOutput } from "@krate/plugin";

interface MyPluginOptions {
  greeting?: string;
}

export const hooks = definePluginHooks<MyPluginOptions>({
  BeforeBuild(ctx, options, krate: Krate): PluginOutput {
    krate.log("building with greeting", options.greeting);
    return { files: [{ path: "note.txt", content: "hi" }] };
  },
  AfterRender(ctx, options, krate: Krate): PluginOutput {
    return {
      html: "<b>" + ctx.html,
      headHTML: "<meta ...>",
      rawCSS: ".x{}",
    };
  },
});

export default function myPlugin(options: MyPluginOptions = {}) {
  return definePlugin({
    name: "my-plugin",
    order: 20,
    module: typeof import.meta !== "undefined" && import.meta.url ? import.meta.url : "",
    options,
  });
}
```

- **Hook signature** - every hook receives `(ctx, options, krate)` where `ctx`
  is the JSON-serialized hook context (lowercase fields like `ctx.html`,
  `ctx.page`, `ctx.outName`, `ctx.headHTML`, `ctx.rawCSS`) and `krate` is the
  richer build context: `{ root, projectRoot, outDir, pagesDir, config, dev,
  devMode, pages, version }`. The `@krate/plugin` types name these
  `BuildContext`, `ParseContext`, `MarkdownContext`, `RenderContext`,
  `PageContext`, `BuildResultContext`, `ServeRequestContext`, and
  `ServeResponseContext`.
- **Document attributes** - the `<html>` and `<body>` elements a page or layout puts
  in `<Head>` appear in `ctx.headHTML` of the `AfterRender` and `AfterPage` hooks, and a
  hook can append its own (`ctx.headHTML += '<html class="dark"></html>'`); they
  set the attributes of the document elements when the page is written, and the
  page's own attributes win over a hook's for the same name. Hooks never see the
  `<html>` and `<body>` tags themselves, because the document is assembled after them.
- **`krate` capabilities** - instead of raw `fs` guesswork or a hand-rolled
  `node_modules` walk, use the host-backed methods: `krate.resolveFile(spec)`
  and `krate.readFile(spec)` (root-anchored; bare specifiers resolve through
  `node_modules`), `krate.emitFile(path, content)` (write into the output
  directory), `krate.writeFileToRoot(rel, content)` (static assets under the
  project root), and `krate.injectHead(html)` / `krate.injectCSS(css)`. Every
  path is anchored to the project root and traversal outside it is rejected.
- **Logging** - `krate.warn(...)` always writes a prefixed warning to stderr;
  `krate.log(...)` is diagnostic output shown only when the build runs with
  `--verbose` (which also prints a per-hook trace: plugin, hook, and duration).
  Plain `console.*` output is prefixed with `[plugin:<name>]` so it is
  attributable.
- **Typed options** - pass your plugin's options type to
  `definePluginHooks<MyOptions>({ ... })` and every hook's `options` argument is
  typed instead of `unknown`:

  ```ts
  interface MyOptions { greeting?: string }
  export const hooks = definePluginHooks<MyOptions>({
    BeforeBuild(ctx, options) { return { html: options.greeting ?? "" }; },
  });
  ```
- **Return value** - hooks return `{ files, routes, generatedPages, html,
  headHTML, rawCSS, scripts, metaTags, ast }` (all optional; may be a Promise;
  `PluginOutput` in `@krate/plugin`). `files` are written into the output
  directory (path traversal is rejected), `routes` become static HTML pages,
  `generatedPages` feed the page pipeline, and
  `html`/`headHTML`/`rawCSS`/`scripts`/`metaTags` mutate the hook context.
  At `AfterParse`, `ctx.program` is the kind-tagged AST document; mutate it and
  return it as `ast` to rewrite the tree. Use
  `ASTTypes` / `isAstKind` from `@krate/plugin` for type-safe `kind` checks
  instead of raw strings.
- **Runtime capabilities** - bundled plugins can use `import fs from 'fs'` /
  `import path from 'path'` (polyfilled) plus Web API polyfills (`fetch`, `URL`,
  `Headers`, `Response`, `TextEncoder`, timers, `process.env`). Non-relative
  third-party imports are left external and unavailable.

## Go plugins

Krate 0.7 does not run Go plugins (`runtime: "go"`), which were deprecated in 0.6. Use a
JavaScript or TypeScript plugin.

## Serve hooks

Two additional request-time hooks run in the dev server: `ServeRequest`
(mutate or short-circuit an incoming request before it is served) and
`ServeResponse` (rewrite a non-streaming response after it has been buffered).
Streaming responses pass through unchanged.

## Config usage (typed)

```ts
import { defineConfig, sitemap, docs } from '@krate/core';
import demoPlugin from './plugins/krate-plugin-demo';

export default defineConfig({
  plugins: [
    sitemap({ baseUrl: "https://example.com" }),
    docs({ contentDir: "src/content/docs", title: "Docs" }),
    demoPlugin({ greeting: "Hello!" }),
  ],
});
```

Each factory returns a **serializable descriptor**: `{ name, order, options }`
(built-ins) or `{ name, order, module, options }` (community plugins, typed by
`definePlugin` of `@krate/plugin`).

## Built-in plugins

| Plugin | Purpose |
|--------|---------|
| `sitemap` | Generates `sitemap.xml` |
| `icons` | `<Icon>` -> Iconify SVG with disk cache |
| `imageprocessing` | `<Image>` -> responsive `<picture>` with srcset |
| `markdown` | Markdown/MDX compilation |
| `csp` | Content Security Policy meta tag |
| `docs` | Documentation site generator with WASM search |

See [Guides: Creating Plugins](/docs/guides/creating-plugins/) for an authoring
walkthrough, [Guides: Customizing Docs](/docs/guides/customizing-docs/),
and the demo plugins in the examples (`examples/plugins/`).
