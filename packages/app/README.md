# @krate/app

Client runtime and host bindings for Krate desktop apps. UI code (TSX in the
system webview) imports host functions; the compiler rewrites those imports into
calls into this package. See `packages/native/PROTOCOL.md` for the wire format.
Part of [Krate Native](https://krate.js.org/docs/native/), which is in [Labs](https://krate.js.org/docs/guides/labs/): outside the core stability promise, and its APIs may change in minor releases.

```sh
npm install @krate/app
```

- `@krate/app`: `call`, `stream`, `hostSignal.signal(name)` (also `signal`), `getClient`,
  `setClient`, `createClient`, `KrateError`, `isKrateError`, `app`.
- `@krate/app/client`: `createClient({ fetch?, origin?, windowId?, createSignal? })`,
  the transport used by generated stubs.
- `@krate/app/host`: `hostSignal(initial)` for host-side TS code.
- `@krate/app/testing`: `mockHost(moduleId, impl)`, `resetHostMocks()`,
  `createFakeHost(registry)` (an in-memory fetch speaking the protocol).
- `@krate/app/driver` (Node only): `launch()` starts the real app under
  `krate native test` and drives its pages, host calls and native events; see
  docs/native/testing.

## Signals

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

## Codec notes

The wire format, including the escape rule for all four tags (`$b`, `$d`, `$m`,
`$s`), is specified in `packages/native/PROTOCOL.md`; `src/wire.ts` implements
it. The golden vectors in `packages/native/wire/testdata` are shared with the Go
codec and run by `test/shared-vectors.test.ts`. A Go `map` arrives as a plain
object, not a `Map`; a `Map` or `Set` argument is accepted by Go as an object
(string keys) / array. Calls with binary arguments are never deduplicated.

## SDK modules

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

## Desktop SDK (UI half)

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

