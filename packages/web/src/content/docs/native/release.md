---
title: Release Builds, Derived Permissions and PGO
order: 11
description: krate native build --release makes one executable per platform with the app inside, derives its permissions, and supports window scopes and PGO of Go host code.
---

# Release builds, derived permissions and PGO

> **Labs.** Part of [Krate Native](/docs/native/), which is in [Labs](/docs/guides/labs/).

`krate native build` produces an app directory that the prebuilt `krate-shell`
runs. `krate native build --release` produces **one executable per platform**
instead: a copy of the shell with the built UI, the host code and the manifest
inside.

```sh
krate native build --release                                  # this machine
krate native build --release --target windows/amd64,darwin/arm64,linux/arm64
```

| Flag | Meaning |
|------|---------|
| `--release` | Make executables. The shells are compiled ahead, so this needs no toolchain; an app with Go host code needs Go, which compiles that code. |
| `--target <os>/<arch>` | `windows`, `darwin` (or `macos`) and `linux`, with `amd64` or `arm64`. Repeat the flag or separate targets with commas. One machine builds all of them. Default: this machine. |
| `--arch universal` | Build for both processors when a target is for macOS. |
| `--out <dir>` | Output directory. Default `dist-native`. |
| `--layout shell\|executable` | `executable` is another way to write `--release`. A plain `krate native build` keeps the shell and `app/` apart. |
| `--package` | [Package](/docs/native/packaging/) every target after building it. |

Output:

```
dist-native/
  linux-amd64/Acme              one executable per target: <os>-<arch>/<productName>[.exe]
  windows-amd64/Acme.exe        opens no console window
  linux-amd64/host/             compiled node, bun, deno or scriptc host children and workers, when the app has them
  linux-amd64/extensions/       browser extensions of the app, which the engines read from disk
  report.json                   permissions with their sites, SDK areas, sizes
```

`report.json` lists each target with its `binary` path (relative to the output
directory) and what has to stay beside it (`host`); `krate native package` reads
it to find the payload. A Windows executable carries the icon, version
information and a DPI-aware manifest from `native.icons` and the app metadata.

The executable opens a window like the shell does; `--browser` serves the app on
a loopback port behind a session token instead (the same protocol as
[`krate-shell --browser`](/docs/native/app-json/)), `--addr` picks the address,
and `--version` prints the product name and version. It runs only the app inside
it, and takes `--dev` only when the app was built with `native.debug`.

## What is in the file

The app is a zip archive inside the copy of the shell, and the shell reads files
out of it as pages ask for them: nothing is unpacked, and text stays compressed.
On Linux and Windows the archive is behind the program's own image. On macOS,
where `codesign` refuses data there, it is part of the image, and the file gets the
ad hoc signature that Apple silicon asks for. Signing with your own certificate
works on all of them, because a signature covers the archive too.

**Go host code** is a program of its own, which runs beside the shell as it does in
development. In the file of a release it travels in the archive. The first start
writes it to the app's cache directory, under a name made of its SHA-256, and each
start checks that hash. An installed app does not need that: `krate native package`
puts the program beside the app, where your signature covers it.

## Finding shells for other systems

npm installs the shell for your machine only. For another target `krate` gets the
same version of `@krate/core-<os>-<cpu>` from the npm registry once (the one in
`npm_config_registry`, or npmjs.org), checks it against the SHA-512 the registry
names, and keeps the shells in its cache directory. To build without the network,
set `KRATE_SHELL_<OS>_<ARCH>` (`KRATE_SHELL_WINDOWS_ARM64`) to a `krate-shell`, or
install the other package next to yours. `--shell` and `KRATE_SHELL` name the shell
for this machine. No shell for a target is
[KR7215](/docs/reference/diagnostics/#kr7215).

## Compile modes

`native.release.compile` decides what `--release` produces:

| Value | Behavior |
|-------|----------|
| `auto` (default), `always` | One executable per target. |
| `never` | The prebuilt-shell layout, as `krate native build` makes it, with a `report.json`. |

An app with Go host code always needs Go (KR7212): the code is type-checked and
compiled with the toolchain.

## Sizes

Two parts of the shell are large and not used by every app: QuickJS, which runs
TypeScript host code, and SQLite, which `@krate/app/kv` and `@krate/app/db` use. A
release takes the smallest shell with what the app needs. The other SDK areas are
in every shell; a page can use only those the
[permissions](#derived-permissions) name.

| The app has | Shell (linux/amd64) | Compressed |
|-------------|---------------------|------------|
| TypeScript host code and `kv` or `db` | 12.3 MB | 5.8 MB |
| TypeScript host code | 10.7 MB | 4.9 MB |
| `kv` or `db` | 10.7 MB | 5.0 MB |
| neither | 9.1 MB | 4.2 MB |

The UI adds its compressed size, and Go host code a program of its own: that of
`examples/native-tasks` is 6.5 MB, and 2.7 MB in the archive. An app whose only host
code is Go is therefore about 11.9 MB: the shell without QuickJS and SQLite, and its
host with the runtime of Go beside it.

## Derived permissions

A native build works out the SDK permissions the app needs from its code and
writes exactly that list to `app.json`, replacing the defaults. An app that
uses no SDK id gets an empty list with `"strictPermissions": true`, which the
shell reads as "nothing" (without the flag an empty list means the
[defaults](/docs/native/sdk/#permissions)). The analysis reads every script file
under `src`, the pages directory and `hostDirs`:

| Source | What counts | Precision |
|--------|-------------|-----------|
| UI code and TypeScript host code | Named imports from `@krate/app/<area>` map to the ids the exported function reaches (`readText` needs `fs:read`, `writeText` needs `fs`). `import * as fs` counts the members used as `fs.name`, and the whole area if `fs` is used any other way. A default import, `export *` or `import()` counts as the whole area. | Imports are read from the syntax tree. A string `"krate/fs.readText"` counts as that id; a string with an unknown or missing operation counts as the whole area. A call whose id is built at run time from a variable is invisible. Files that nothing imports still count. |
| Go host code | Imports of `.../packages/native/sdk/<area>` in the Go packages the UI imports and in their dependencies. | The import decides whether the shell needs SQLite, not which permissions the page gets: Go host code is trusted and never permission-gated. |

An export that reaches several permissions (the window `Window` class) counts
all of them; every window id shares the `window` permission, so this is exact in
practice. Permissions that imply others are listed once (`fs` covers `fs:read`).

### The allowlist

`native.permissions` in the config is an optional **allowlist**. When it is set,
every permission the code needs must be covered by it, or the build fails with
[KR7210](/docs/reference/diagnostics/#kr7210) naming the import site:

```
src/pages/index.tsx:3:1: [KR7210] readText from @krate/app/fs needs the "fs:read"
permission, which native.permissions does not allow
  hint: add "fs:read" to native.permissions in the config, or remove the call
```

The allowlist does not widen anything: `app.json` always holds the derived list.
`krate native build` (without `--release`) derives and checks too; `krate native
dev` keeps the configured list or the defaults.

### Seeing what was derived

`krate native check` and `krate check` (when the config has a `native` block)
print a capability report: each permission with the first sites that need it, the
allowlist. `report.json` holds the same data for tools:

```json
{
  "appId": "com.acme.app", "productName": "Acme", "version": "1.0.0",
  "layout": "executable",
  "permissions": [
    {"name": "fs:read", "sites": [{"file": "src/pages/index.tsx", "line": 1, "col": 1, "kind": "ui", "symbol": "readText from @krate/app/fs"}]}
  ],
  "allowlist": ["kv", "fs"],
  "areas": {"linked": ["app", "badge", "db", "fs", "kv"], "shaken": []},
  "hostJs": true, "goHost": false,
  "targets": [{"target": "linux/amd64", "binary": "linux-amd64/Acme", "size": 12500000}]
}
```

`kind` is `ui` or `host` (a TypeScript host module). `layout` is `executable`, or
`app-dir` for a shell with the app beside it. `areas.shaken` names the areas that
the shell of the release does not have, and `goImports` the areas that Go host code
imports.

## Per-window scopes

`native.window.permissions` narrows what the page of the main window may use to a
list that must be a subset of the app's permissions. An empty list leaves the page
nothing. The `window.open` option of the SDK does the same for windows opened at
run time:

```ts
import { open } from "@krate/app/window";
await open({ path: "/preview", permissions: ["kv"] });
```

A window opened without the option inherits the scope of the window that opened
it, and an explicit list must be a subset of the opener's, so a narrow window
cannot open a wide one (it fails with `permission_denied`). Go host code is not
affected.

Plugin ops are checked the same way, against their `plugin:<name>.<permission>`
(a host signal when the page subscribes).

The check runs on every UI call, against the window or view the call came from.
The platform layer tags every request with the webview that made it (on Linux
WebKitGTK's `webkit_uri_scheme_request_get_web_view`, on macOS the `webView`
argument of `startURLSchemeTask`, on Windows the WebView2 that raised
`WebResourceRequested`), and the shell maps that webview to its window and scope.
The `x-krate-window` header that page script can set is **ignored** in a native
window, so a scoped page cannot claim another window's id. A request from a
webview the shell cannot place gets an empty scope: it can use no SDK id.

The shell still opens a scoped window at a URL with a `__krate_win` query
parameter and injects a small script into every HTML page that keeps the id in
`sessionStorage` and sets it as the client's window id. In a native window that
only keeps the id across reloads and released windows; the header it feeds is not
trusted.

Browser mode (`krate native dev --browser`) is the exception: there are no native
webviews to bind requests to, so the header is the identity and a script in a
tab can send another window's id. Scopes there narrow what a window's own code does
by accident; they are not a boundary.

> A scope limits what a window's code may ask the host to do. It does not isolate
> the window's origin: every window and view shares the `krate://app` origin, so
> pages of different scopes can read each other's `localStorage` and cookies. Do
> not load content you do not trust into a window and rely on its scope alone.
> The [views](/docs/native/views/#scopes-and-identity) page covers scopes of views.

## Profile-guided optimization

```sh
krate native profile        # build, run, use the app, close it
krate native build --release
```

`krate native profile` makes a CPU profile of the **Go host code** of an app: it
builds a release of the app, runs it with `KRATE_CPUPROFILE` set, and copies the
profile of the Go host to `native.release.pgo` (default `native.pgo` in the
project root) when the app ends. Use the app the way users do: open the windows,
call the host functions that matter, then **close the window or press Ctrl-C**
(a killed process writes no profile; on Windows close the window). `--browser`
runs the app in browser mode and prints its URL; `--out <file>` writes the
profile elsewhere (`--memory` measures memory instead; see
[Measuring memory](#measuring-memory)).

Commit the file: every later `--release` build finds it and passes `-pgo=<file>`
to the compiler of the Go host, typically a few percent faster at the cost of a
longer compile. The shell is compiled ahead and TypeScript host code is
interpreted, so neither has anything of a profile: for an app without Go host
code the command stops with `KR7214`. A configured `native.release.pgo` that does
not exist is a note, not an error. Without a profile nothing changes.

Missing: the Go version profiled the shell and QuickJS as well.

## Measuring memory

```sh
krate native profile --memory [dir] [--idle 30s] [--out dist-native]
```

`--memory` builds the app, runs it in the shell that a release of it would use and
samples every process it owns:
the shell, the Go host child, JavaScript host children and the webview's own
processes. Each sample reports **PSS** and **private dirty** memory per role, next
to a **floor** (a blank one-line page, same shell and window size, no host code),
and their difference. PSS counts a shared page once, split between the processes
that map it; private dirty is memory only that process holds. Summed resident size
counts shared WebKit libraries once per process and is not used.

Samples: after the load event plus 5 s (`afterLoad`), after `--idle` more
(`afterIdle`, default 30 s; `0s` skips it), after navigating through every
prerendered route three times (`afterStorm`), and with the window hidden
(`hidden`, only for an app that has the `window` permission). The table is
printed and stored as the `memory` section of `<out>/report.json`: per sample, per
role `pss` and `privateDirty` in bytes for `app`, `floor` and `appMinusFloor`.

Linux reads `/proc/<pid>/smaps_rollup`. macOS reports `phys_footprint` (what
Activity Monitor shows) for both numbers and Windows reports private bytes; there
the webview's processes are found through WebKit and WebView2 APIs and some may be
missing (the report's `notes` say which). The same data is available from a
running `--dev` shell as the `memory` control command and `GET /__krate/dev/memory`.
