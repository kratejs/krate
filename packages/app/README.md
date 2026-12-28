# <img src="https://krate.js.org/logo.svg" width="28" height="28" align="absmiddle" alt=""> @krate/app

What the UI of a Krate desktop app uses to talk to the system and to your host code.

[![npm](https://img.shields.io/npm/v/@krate/app?color=c2410c&label=npm)](https://www.npmjs.com/package/@krate/app) [![Labs: may change in minor releases](https://img.shields.io/badge/Labs-may_change_in_minor_releases-57606a)](https://krate.js.org/docs/guides/labs/) [![License](https://img.shields.io/badge/license-Apache--2.0-57606a)](https://github.com/kratejs/krate/blob/main/LICENSE)

[Krate Native](https://krate.js.org/docs/native/) · [Data and system](https://krate.js.org/docs/native/sdk/) · [Windows and dialogs](https://krate.js.org/docs/native/sdk-ui/) · [Testing](https://krate.js.org/docs/native/testing/)

## Install

```sh
krate native init my-app     # a new desktop app has it already
npm install @krate/app
```

## Example

```tsx
import { useState } from "react";
import { openFile } from "@krate/app/dialog";
import { readText } from "@krate/app/fs";

export default function Home() {
  const [text, setText] = useState("");
  async function open() {
    const [file] = await openFile();
    if (file) setText(await readText(file));
  }
  return (
    <main>
      <button onClick={open}>Open a file</button>
      <pre>{text}</pre>
    </main>
  );
}
```

Your own host functions are imported like any module, and the compiler turns the import into a call.
The app's `permissions` list says which calls work. One without its permission fails with a
`KrateError` of code `permission_denied`.

## What is in it

| Import | For |
|---|---|
| `@krate/app` | `call`, `stream`, `signal`, `createClient`, `setClient`, `KrateError`, `isKrateError` |
| `/os`, `/fs`, `/db`, `/kv` | Folders and secrets, files, SQLite, key-value storage |
| `/window`, `/dialog`, `/menu`, `/tray`, `/clipboard`, `/shortcut`, `/notify` | The desktop |
| `/chrome` | Title bars, backdrops, dock and jump lists |
| `/page`, `/downloads`, `/cookies` | Printing, PDF, find and zoom, downloads, cookies |
| `/badge`, `/screen`, `/power`, `/login`, `/theme`, `/crash` | Badges, displays, power, start at login, theme, crash reports |
| `/media`, `/port`, `/worker`, `/offscreen`, `/automation`, `/extension`, `/remote` | Camera and microphone, workers, hidden windows, remote pages |
| `/updater` | Updates |
| `/permission` | What the app may do |
| `/testing`, `/driver` | Fake hosts for unit tests, and driving the real app |

<details>
<summary><b>What each module has</b></summary>

These wrap the Go SDK (`packages/native/sdk`). Each call is a host id
`krate/<area>.<name>`; `packages/native/sdk/ids.go` lists every id with its
permission and types, and a Go test checks these files against it. The app's
`permissions` list in `app.json` decides which ids work; a call without its
permission rejects with `KrateError` code `permission_denied` and
`data.permission`. See [Native SDK: data and system](https://krate.js.org/docs/native/sdk/) for the tables.

- `@krate/app/os`: `appDataDir`, `cacheDir`, `configDir`, `logDir`, `tempDir`,
  `info`, `openExternal`, `secretSet`, `secretGet`, `secretDelete`.
- `@krate/app/fs`: `readFile`, `readText`, `readDir`, `stat`, `exists`,
  `writeFile`, `writeText`, `mkdir`, `remove`, `rename` (scoped to the app
  directories and paths the user granted in a dialog).
- `@krate/app/db`: `query`, `exec`, `transaction` on the app's SQLite database.
- `@krate/app/kv`: `get`, `set`, `delete`, `keys`.
- `@krate/app/permission`: `query`, `isPermissionDenied`, `deniedPermission`.
- `@krate/app/badge`, `/screen`, `/power`, `/login`, `/theme` and `/crash`: badge and progress
  on the app icon, displays, power and idle state, launch at login, the system theme and
  crash reports; see [OS integration](https://krate.js.org/docs/native/system/).

### The desktop

`@krate/app/updater` (`check`, `download`, `apply`, `relaunch`, `update`) needs the
`updater` permission and `native.updater` in the config.

`@krate/app/window`, `/dialog`, `/clipboard`, `/menu`, `/tray`, `/shortcut`,
`/notify` and `/app` call the host functions `krate/<area>.<Name>` and subscribe
to the streams `krate/<area>.events` (`onMenu(id, fn)`, `onClick`, `onEvent`,
`onCloseRequested`, `onAction`, `onSecondInstance`). Each id is gated by the
same `permissions` list as the data modules (a missing permission rejects with
`permission_denied`; `tray`, `shortcut` and `clipboard:read` are off unless
listed); see [Windows, dialogs and the desktop](https://krate.js.org/docs/native/sdk-ui/).

`@krate/app/chrome` controls window chrome: title bar styles, backdrops and vibrancy, the
Windows caption buttons, traffic lights, document state, sheets, native tabs, thumbnail buttons,
jump lists, the share menu and the dock. Calls a platform lacks reject with `unsupported`; see
[Window chrome](https://krate.js.org/docs/native/window-chrome/).

`@krate/app/page` (print, `printToPdf`, `find`, `zoom`, `setZoom`, `capture`),
`/downloads` (`configure`, `list`, `cancel`, `onEvent`, `onDone`) and `/cookies`
(`list`, `get`, `set`, `delete`, `clearSiteData`) control the web contents of a view, the
downloads the page starts and the cookies; they need the `page`, `downloads` and
`cookies` permissions (off unless listed or derived). See [Web
contents](https://krate.js.org/docs/native/webcontents/).

`@krate/app/window` also splits a window into several webviews: `main().addView({ path,
side, size, minWidth, permissions })` returns a `View` (`remove`, `focus`, `navigate`,
`post`), `window.setLayout(split(...))` and `window.layout()` set and read the pane
tree (`pane(view, { height: 40 })` keeps a pane at a fixed size, for a custom title
bar), `onViewEvent` reports added, navigated, removed and closed views, and
`onViewMessage` receives what another view `post`ed. See [Views and split panes](https://krate.js.org/docs/native/views/).

`@krate/app/media` (camera, microphone, screen and location permission policy and
requests), `/port` (message ports between views, windows and workers), `/worker` and
`/worker-host` (worker processes: start them from the UI, and the API a worker module
uses), `/offscreen` (never-shown windows and frame snapshots), `/automation`
(DevTools-protocol access, dev and `native.debug` only), `/extension` (browser
extensions) and `/remote` (web pages that cannot reach the app) follow the same
permission model. See [Camera, microphone and location](https://krate.js.org/docs/native/media/),
[Workers, ports, offscreen and automation](https://krate.js.org/docs/native/processes/) and
[Remote content](https://krate.js.org/docs/native/remote/).

</details>

<details>
<summary><b>Signals from the host</b></summary>

`signal(name)` returns a callable getter (`Count()`) with `.subscribe(fn)`. The
value is `undefined` until the first frame arrives. To make reads reactive,
pass the runtime's factory once at startup:

```ts
import { createSignal } from "@krate/runtime";
import { createClient, setClient } from "@krate/app";
setClient(createClient({ createSignal }));
```

`@krate/runtime` is not imported by this package, so there is no dependency
cycle and no hard dependency.

</details>

<details>
<summary><b>The wire format (contributors)</b></summary>

The wire format, including the escape rule for all four tags (`$b`, `$d`, `$m`,
`$s`), is specified in `packages/native/PROTOCOL.md`; `src/wire.ts` implements
it. The golden vectors in `packages/native/wire/testdata` are shared with the Go
codec and run by `test/shared-vectors.test.ts`. A Go `map` arrives as a plain
object, not a `Map`; a `Map` or `Set` argument is accepted by Go as an object
(string keys) / array. Calls with binary arguments are never deduplicated.

</details>

---

Part of [Krate](https://github.com/kratejs/krate): write React and Next.js, ship no React.
[Docs](https://krate.js.org/docs/) · [Issues](https://github.com/kratejs/krate/issues) · [Changelog](https://github.com/kratejs/krate/blob/main/CHANGELOG.md)
