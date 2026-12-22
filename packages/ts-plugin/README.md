# @krate/ts-plugin

TypeScript language service plugin for [Krate](https://krate.js.org). Krate's
component tier decorators (`@server`, `@static`, `@runtime`, `@client`, `@host`,
`@renderer`) are compile-time syntax that only the Krate compiler understands.
This plugin removes the errors TypeScript would otherwise show for them in your
editor. It does not change types or any other diagnostics.

## Install

```sh
npm install -D @krate/ts-plugin
```

Scaffolded projects already include it.

## Usage

Add it to `tsconfig.json`:

```json
{
  "compilerOptions": {
    "plugins": [{ "name": "@krate/ts-plugin" }]
  }
}
```

Language service plugins only run in editors. VS Code looks for them next to the
TypeScript version it runs, so tell it about your project in
`.vscode/settings.json` (scaffolded projects have this file):

```json
{
  "js/ts.tsdk.path": "node_modules/typescript/lib",
  "js/ts.tsdk.promptToUseWorkspaceVersion": true,
  "js/ts.tsserver.pluginPaths": ["."]
}
```

`pluginPaths` finds the plugin with VS Code's own TypeScript, and the other two
offer the version your project installs. Older versions of VS Code and editors
built on them call these settings `typescript.tsdk`,
`typescript.enablePromptUseWorkspaceTsdk` and `typescript.tsserver.pluginPaths`.
In a monorepo, `pluginPaths` is relative to the folder you open: name the app
there (`["./apps/web"]`).

The native TypeScript server (the TypeScript Go extension, or TypeScript 7) does
not load language service plugins, so it shows the errors.

On the command line, `tsc` ignores language service plugins. Use
`krate typecheck` instead, which generates route types and runs `tsc --noEmit`
without the tier-decorator errors.

## How it works

`src/plugin.ts` wraps the language service and filters the syntactic and
semantic diagnostics TypeScript reports for a tier decorator line (codes 1206,
1212, 1213, 1214, and the "cannot find name" error for the decorator name). The
rules are kept in step with the compiler's `internal/typecheck` package, and
`isTierDiagnostic` is exported for tests.

## Docs

- [TypeScript setup](https://krate.js.org/docs/guides/typescript-setup/)
- [Component tiers](https://krate.js.org/docs/core-concepts/component-tiers/)
- [CLI reference](https://krate.js.org/docs/cli/) for `krate typecheck`

## License

Apache-2.0
