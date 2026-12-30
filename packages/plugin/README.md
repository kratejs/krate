# <img src="https://kratejs.com/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/plugin

Types and helpers for writing Krate plugins, check rules and docs themes.

[![npm](https://img.shields.io/npm/v/@krate/plugin?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/plugin) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Creating plugins](https://kratejs.com/docs/guides/creating-plugins/) · [Quality checks](https://kratejs.com/docs/features/quality-checks/) · [Docs themes](https://kratejs.com/docs/guides/customizing-docs/)

## Install

```sh
npm install -D @krate/plugin
```

Only needed to write a plugin, not to use one. The helpers disappear when Krate bundles the plugin.

## Example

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

Use it in the config:

```ts
// krate.config.ts
import { defineConfig } from "@krate/core";
import demoPlugin from "./plugins/demo";

export default defineConfig({ plugins: [demoPlugin({ greeting: "Hi" })] });
```

## What is in it

| For | What there is |
|---|---|
| **Plugins** | `definePlugin`, `definePluginHooks`, `PluginOutput`, `Krate`, and a type for the context of each hook |
| **Markdown** | `defineMarkdownPlugin`, for `markdown.plugins` |
| **Checks** | `defineCheckRule`, for `checks.custom` |
| **Docs themes** | `defineDocsTheme` and the types of its options |
| **Syntax tree** | `AstNode`, `AstNodeOf`, `AST_KINDS`, `isAstKind` |

The hooks: `BeforeBuild`, `GenerateRoutes`, `AfterParse`, `AfterMarkdownParse`, `AfterRender`,
`AfterPage`, `AfterBuild`, `ServeRequest` and `ServeResponse`.

Krate 0.7 does not run Go plugins, so `defineGoPlugin` has no use there.

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://kratejs.com/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
