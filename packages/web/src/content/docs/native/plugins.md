---
title: Native Plugins
order: 11
description: Native plugins are missing in the Rust version of Krate Native. What they were, what an app that lists one gets, and how to move a plugin into host code.
---

# Native Plugins

> **Missing.** The Rust version of [Krate Native](/docs/native/) has no native
> plugins. Everything a plugin did is possible in
> [Go host code](/docs/native/go-host/) of the app itself.

In the Go version a native plugin was a Go package that was linked into the
shell, with a manifest (`krate-plugin.json`), a generated TypeScript module
(`krate/plugin/<name>`) and permissions of its own (`plugin:<name>.<permission>`).
`native.plugins` turned one on. The shell is compiled ahead now and links no Go
code, so there is no place for such a package.

These are missing with it:

| Missing | In its place |
|---------|--------------|
| `native.plugins` | An app that lists one stops with an error (`KR7256`). |
| `krate native plugin init` | `krate native init --go` makes an app with Go host code. |
| Ops, streams and signals of a plugin | Exported functions, streams and signals of a Go file: [Go host code](/docs/native/go-host/). They are generated in the same way, with the same types. |
| The generated module `krate/plugin/<name>` | Import the Go file: `import { info } from "../lib/system.go"`. |
| `ts` helpers of a plugin | A TypeScript module of the app, or of a package on npm. |
| Permissions of a plugin | None. Host code of the app is trusted, and its functions are what the app exports. |
| Hooks of the shell (the plugin context) | The SDK packages for Go: windows, menus, tray and events ([SDK](/docs/native/sdk-ui/#from-go)). |

Build-time [plugins of the compiler](/docs/guides/creating-plugins/), which are JavaScript,
are not affected.

## Moving a plugin into the app

1. Put the Go package of the plugin into the module of the app, or require it in
   the `go.mod` of the app when it is published.
2. Write a Go file under `src/lib` that exports what the page calls. Only the
   package that the page imports is bound, so a wrapper of a line for each op is
   enough:

   ```go
   // src/lib/system.go
   package lib

   import (
   	"context"

   	"example.com/system-info/info"
   )

   func Info(ctx context.Context) (info.Info, error) { return info.Read(ctx) }
   ```

3. Change the imports of the pages from `krate/plugin/system-info` to the file.
4. Remove `native.plugins` and the entries `plugin:...` of `native.permissions`.

The code runs in the Go host child, a process of its own beside the shell. What
needs the main thread of the shell (views of AppKit or Win32 inside of the
window) cannot be done from there.
