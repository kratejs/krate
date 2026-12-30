---
title: Krate Native (Labs)
order: 1
description: Build a desktop app from a Krate project - TSX UI in a system webview, host code in Go, Rust or TypeScript.
template: hero
hero:
  title: Build for desktop
  tagline: Bring a TSX interface to macOS, Windows and Linux. Call TypeScript, Rust or Go on the host through the system webview.
  actions:
    - link: /docs/native/getting-started/
      text: Create an app
    - link: /docs/native/sdk-ui/
      text: Explore the SDK
      variant: secondary
---

```sh
npx @krate/core@beta native init my-app
```

## Start building

- [Run locally](/docs/native/dev/) · Edit the UI and reload host functions.
- [Call host code](/docs/native/host-code/) · Connect a button to Rust, Go or TypeScript.
- [Open a window](/docs/native/views/) · Arrange panes and control web content.
- [Package your app](/docs/native/packaging/) · Prepare installers for each platform.

## Try the clipboard

This preview copies the text you enter using your browser's clipboard.
In a desktop app, grant the `clipboard` permission and use the [Native SDK](/docs/native/sdk-ui/).

```ts
import * as clipboard from "@krate/app/clipboard";
await clipboard.writeText("Hello from Krate");
```

## Moving an existing project

[From Electron](/docs/native/from-electron/) · [From Tauri](/docs/native/from-tauri/) ·
[Replacing plugins](/docs/native/plugins/)

## What's new

- [0.7 beta.1 · Experimental native renderer](/docs/native/renderer/)
- [0.7 alpha.7 · Embedded TypeScript with Opon](/docs/native/runtimes/)
- [0.7 alpha.5 · Rust host code](/docs/native/rust-host/)

**Labs** · The Native SDK and configuration may change between releases.
Check [platform support](/docs/guides/compatibility/#krate-native) before choosing a target.
Native apps prerender all routes. Use host functions for local data and operating system access.

## Quick start

```typescript
// krate.config.ts
import { defineConfig } from "@krate/core";

export default defineConfig({
  native: {
    appId: "com.acme.app",
    productName: "Acme",
    window: { width: 1280, height: 800 },
  },
});
```

```sh
krate native check
```

`krate native check` loads the config, decides which modules and functions are
host code, reports conflicts and native-target errors, and prints the host
modules it found.

## The `native` config block

| Key | Default | Notes |
|-----|---------|-------|
| `appId` | none | Reverse-DNS id such as `com.acme.app` |
| `productName`, `version` | none | `version` is semver |
| `platforms` | `windows`, `macos`, `linux` | |
| `icons` | none | Path of the source icon, shown on the app's windows (and the dock in dev) as well as in packages ([Icons](/docs/native/packaging/#icons)) |
| `window` | 1280 x 800, `resizable: true`, `titleBar: "native"` | `titleBar` is `native`, `hidden` or `none`, with `transparent`, `backdrop`, `vibrancy`, `titleBarOverlay` and `trafficLightPosition` next to it ([Window chrome](/docs/native/window-chrome/)); `permissions` [narrows](/docs/native/release/#per-window-scopes) the main window's page; `keepAlive: true` keeps the app running with no window open, for tray apps ([background mode](/docs/native/memory/#windows-and-background-mode)); `contextMenu: "default" | "none" | "custom"` ([the webview context menu](/docs/native/sdk-ui/#the-webview-context-menu)) |
| `permissions` | no restriction | An optional allowlist of [SDK permission names](/docs/native/sdk/#permissions). A build [derives](/docs/native/release/#derived-permissions) the permissions the code needs, writes them to `app.json`, and fails (KR7210) if one is not listed. Unknown names fail the config check |
| `deepLinks` | none | URL schemes without `://` |
| `fileAssociations` | none | File types the app opens: `ext` (without the dot), `name`, `mime`, `role` (`editor` or `viewer`), `icon`. See [Files](/docs/native/files/) |
| `host` | `runtime: "opon"` | `runtime` is `opon`, `node`, `bun`, `deno` or `scriptc`; `scriptc` needs `experimental.scriptc: true`; `islands` maps a package to `node`, `bun`, `deno` or `opon` |
| `release` | `compile: "auto"`, `pgo: "native.pgo"` | `compile: "never"` keeps the shell and the app directory apart; `auto` and `always` make one executable ([release builds](/docs/native/release/)); `pgo` is the CPU profile of the Go host that `krate native profile` writes and `--release` uses |
| `bundle` | none | `macos.category`, `windows.publisher`, `windows.installer` (`msix` or `nsis`), `windows.webview2` (`download`, `embed`, `fixed` or `none`) with `windows.webview2Path`, `linux.formats` (`deb`, `rpm`, `appimage`) |
| `updater` | none | `url` (https, may contain `{target}`, `{version}`, `{channel}`) and `publicKey`, both required; optional `channel`, `maxStarts`, `healthTimeout`, `confirm` (see [Updates](/docs/native/updater/)) |

Unknown keys inside the block warn like the other config blocks. The top-level
`hostFunctions` and `hostDirs` lists mark host code; see
[Host code](/docs/native/host-code/).
