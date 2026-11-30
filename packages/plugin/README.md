# @krate/plugin

TypeScript types and helpers for writing [Krate](https://krate.js.org) plugins:
JavaScript community plugins, Go-plugin descriptors, markdown transforms,
custom quality-check rules and docs themes. It is for plugin and theme authors;
an app that only uses plugins does not need it.

The `define*` helpers are identity functions that exist for type checking. They
are erased when Krate bundles a plugin for its embedded QuickJS runtime, so a
plugin works without this package present at run time.

## Install

```sh
npm install -D @krate/plugin
```

Node 20 or newer. `@krate/core` depends on this package for its config types.

## Usage

A JS plugin is a module with a `hooks` export and a default factory used from
`krate.config.ts`:

```ts
// plugins/demo/index.ts
import { definePlugin, definePluginHooks } from "@krate/plugin";
import type { PluginOutput } from "@krate/plugin";

interface DemoOptions {
  greeting?: string;
}

export const hooks = definePluginHooks<DemoOptions>({
  BeforeBuild(ctx, options, krate): PluginOutput {
    krate.log("greeting =", options.greeting);
    return { files: [{ path: "demo-notice.txt", content: "hi" }] };
  },
  AfterRender(ctx): PluginOutput {
    return { headHTML: '<meta name="generator" content="demo">' };
  },
});

export default function demoPlugin(options: DemoOptions = {}) {
  return definePlugin({ name: "demo", module: import.meta.url, options });
}
```

```ts
// krate.config.ts
import { defineConfig } from "@krate/core";
import demoPlugin from "./plugins/demo";

export default defineConfig({ plugins: [demoPlugin({ greeting: "Hi" })] });
```

## Exports

- Plugins: `definePlugin`, `definePluginHooks`, `defineGoPlugin`, and the types
  `PluginHooks`, `PluginDescriptor`, `GoPluginDescriptor`, `PluginOutput`,
  `Krate`.
- Hook contexts: `BuildContext`, `BuildResultContext`, `ParseContext`,
  `MarkdownContext`, `RenderContext`, `PageContext`, `ServeRequestContext`,
  `ServeResponseContext`, and their result types. The nine hooks are
  `BeforeBuild`, `AfterParse`, `AfterMarkdownParse`, `AfterRender`,
  `GenerateRoutes`, `AfterPage`, `AfterBuild`, `ServeRequest` and
  `ServeResponse`.
- Markdown: `defineMarkdownPlugin(transform)` for an `AfterMarkdownParse`
  transform listed under `markdown.plugins`.
- Checks: `defineCheckRule(fn)` for custom rules listed under `checks.custom`.
- Docs themes: `defineDocsTheme` and the docs option types
  (`DocsLayoutProps`, `DocsSidebarItem`, `DocsSearchOptions`, ...).
- AST: `AstNode`, `AstNodeOf`, `AST_KINDS`, `isAstKind` and related types for
  plugins that inspect the parsed program.

Go plugins are written against the Go SDK in `packages/compiler/pluginsdk`;
`defineGoPlugin` only types the npm descriptor that points at the binaries.

## Docs

- [Plugins](https://krate.js.org/docs/features/plugins/)
- [Creating plugins](https://krate.js.org/docs/guides/creating-plugins/) - hooks, the `krate` capability API, Go plugins
- [Quality checks](https://krate.js.org/docs/features/quality-checks/) - custom rules
- [Customizing docs](https://krate.js.org/docs/guides/customizing-docs/) - docs themes
- [Config reference](https://krate.js.org/docs/reference/config/) - `markdown.plugins` and `checks.custom`

## License

Apache-2.0
