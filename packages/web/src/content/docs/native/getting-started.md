---
title: Getting Started with Krate Native
order: 2
description: Create a Krate Native app with krate native init, build its app directory with krate native build, and know how pages, dynamic routes and host calls behave.
---

# Getting Started

> **Labs.** Part of [Krate Native](/docs/native/), which is in [Labs](/docs/guides/labs/) and under construction.

## Create an app

Run the starter once. For Go or Rust host code, append `--go` or `--rust`
to the first command.

```sh
npx @krate/core@beta native init my-app
cd my-app
npm install
```

`init` writes `krate.config.ts` (with a `native` block), `package.json`,
`tsconfig.json`, `src/pages/index.tsx` and `src/lib/greet.host.ts`. It refuses to
overwrite an existing file (`KR7205`). With `--go` it also writes a `go.mod`, and
`src/lib/tasks.go` with a host function and a host signal. Outside the Krate
repository the `go.mod` does not require the host module yet; run
`go get github.com/kratejs/krate/packages/native`.

The UI needs two npm packages next to `@krate/core`: `@krate/app` (the host call
client, imported by the generated stubs) and `@krate/runtime`.

With `--rust`, the starter also creates `Cargo.toml` and `src/lib/tasks.rs`.

Use quotes around paths containing spaces. If a file blocks a required
directory or a starter subfolder is a symbolic link, `init` stops before
writing the starter. Move the blocking entry or use a new directory.

## Build

From the app directory, use the starter’s build script to run the local Krate CLI.

```sh
npm run build
```

Pass build options after `--`, for example `npm run build -- --release`.
The underlying command accepts these options.

```sh
krate native build [dir] [--out dist-native] [--target linux/arm64] [--shell <path>] [--release]
```

`krate native build` produces an **app directory**, `dist-native/app/`, that the
prebuilt shell runs:

```sh
krate-shell dist-native/app
```

The launch command uses the full path so you can run it from the directory
where you invoked the build. On Windows use PowerShell. In a directory build,
an executable named `App` (in any letter case) becomes `app-bin` on macOS and
Linux to keep it separate from the `app/` folder. Windows uses `App.exe`.

When a shell is available without building it (`--shell`, `$KRATE_SHELL`, or the
`krate-shell` that the `@krate/core-<platform>` package puts next to `krate`),
the build also writes a runnable distributable:

```
dist-native/linux-amd64/
  My App          the shell, renamed to the product name (My App.exe on Windows)
  app/            a copy of the app directory
```

Run `dist-native/linux-amd64/My\ App` directly, or hand the directory to
`krate native package`. Check the machine with `krate native doctor`.

The build

1. loads the config and runs the same checks as `krate native check`; any error
   stops the build, and nothing is written;
2. splits host code from the UI: TypeScript host code becomes `host/host.js`, Go
   host code becomes `gohost/krate-gohost` and Rust host code becomes
   `rusthost/krate-rusthost`;
3. prerenders every route into `dist/`;
4. works out the SDK permissions the code needs ([derived permissions](/docs/native/release/#derived-permissions)) and
   writes [`app.json`](/docs/native/app-json/) with them.

| Flag | Meaning |
|------|---------|
| `--out <dir>` | Output directory; the app is `<dir>/app`. Default `dist-native`. |
| `--target <os>/<arch>` | Target platform: `linux`, `darwin` (or `macos`), `windows`, with `amd64` or `arm64`. Default: this machine. Go cross-compiles with `CGO_ENABLED=0`. |
| `--release` | Make one executable per `--target` instead (comma-separated or repeated): `dist-native/<os>-<arch>/<productName>`. See [Release builds](/docs/native/release/). |
| `--shell <path>` | The shell for the distributable. Without it the shell is `$KRATE_SHELL`, or the `krate-shell` next to the `krate` executable, which is for this machine only. |

## Check the machine

```sh
krate native doctor [dir] [--shell <path>] [--json]
```

`doctor` reads the config and reports what the app needs and what is there:

- **Rust** (cargo 1.88 or newer): required only for
  [Rust host code](/docs/native/rust-host/).
- the **Go toolchain**: required for Go host code and Go build functions.
- the **shell binary** and where it is (see
  [Finding the shell](/docs/native/dev/#finding-the-shell));
- the **system webview**, asked of the shell itself (`krate-shell --doctor`
  prints it as JSON): on Linux the WebKitGTK 4.1 version (2.40 or newer) with
  the library paths and whether a display is reachable; on macOS the OS version
  (WKWebView is part of the system); on Windows the WebView2 Runtime version
  from the registry;
- the **packaging and signing tools** for this OS (`appimagetool`,
  `flatpak-builder`, `snapcraft`, `gpg`, `makensis`, `hdiutil`, `codesign`,
  `xcrun` for notarytool, `signtool` or `osslsigncode`; `.deb` and `.rpm` files
  need none). A tool is required only when the config picks the format
  that needs it on its home OS; the rest are listed as optional;
- the **host runtime** the config selects: `node`, `bun` or `deno` with their
  version against `native.host.version`, or `scriptc` with its linker.

```
Krate Native doctor (linux/amd64)

Toolchain
  ok       Go               go1.26.1 (/usr/local/go/bin/go); ...

Shell
  ok       krate-shell      .../node_modules/@krate/core-linux-x64/bin/krate-shell

Webview
  ok       WebKitGTK 4.1    2.54.0 (needs 2.40 or newer); Debian GNU/Linux 13 (trixie)
                            /usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0.24.3
  ok       display          x11 (:0)

Packaging and signing
  MISSING  appimagetool     not found on PATH; builds .AppImage (native.bundle.linux.formats)
  -        osslsigncode     not found on PATH; optional: signs Windows packages off Windows
```

`doctor` exits 1 when a required item is `MISSING`. A missing display is only a
warning: builds and `--browser` mode work without one. `--json` prints the same
items for scripts.

## Pages in a native app

Every route is prerendered. There is no server, so SSR, ISR, streaming, API
routes, middleware, runtime components and server actions are errors
([Host code](/docs/native/host-code/#native-target-restrictions)).

### Calling host code

Import host code and call it. Host functions are asynchronous: call them from
event handlers and effects.

```tsx
import { createSignal } from "@krate/runtime";
import { Add, Count } from "../lib/tasks.go";
import { greet } from "../lib/greet.host";

export default function Home() {
  const [msg, setMsg] = createSignal("");
  return (
    <main>
      <p>Open tasks: {Count()}</p>
      <button onClick={() => Add("write docs")}>Add</button>
      <button onClick={async () => setMsg(await greet("world"))}>Greet</button>
      <p>{msg()}</p>
    </main>
  );
}
```

**Host calls never run at build time.** The generated stubs are lazy: when the
compiler prerenders a page, a host function call or a host signal read yields no
value, and the page is rendered with an empty slot where the value would go. The
slot is filled in the webview. A page that reads a host signal (`Count()`)
always ships client code, even if it has no event handler, so the slot is never
left empty at run time. Do not use the result of a host call to decide the
structure of the page at build time (a top-level `await List()` is a build
error, `KR7102`); keep it in a signal that an effect or handler sets.

**Host signals are reactive.** The first host access on a page installs a host
client built on the Krate runtime's `createSignal`, so `Count()` in JSX or in an
effect is tracked and updates when the host pushes a new value.

### Dynamic routes

A page such as `src/pages/tasks/[id].tsx` is prerendered once, as a **shell**
(`tasks/[id]/index.html`), and listed in `app.json` under `fallbacks`. The shell
serves every URL that matches the pattern and has no file of its own, so
`/tasks/1` and `/tasks/anything` show the same page. In the webview, a small
inline script matches the address bar against the route and fills in the
parameters: `useParams()` works as on the web, and text, attributes and the
title that the page built from a parameter are replaced before the page
hydrates, also after a soft navigation.

With `generateStaticParams`, those parameters are prerendered as their own files
and the shell is still written for all other values. Set
`export const dynamicParams = false` to close the set: no shell and no
fallback, only the listed parameters.

### Navigation and view transitions

Use `<Link>` for navigation inside the app: it is a soft navigation that keeps
the window and the host connections, as on the web. A plain `<a href>` is a full
page load. A native build turns View Transitions off, whatever the top-level
`viewTransitions` says (a site can opt in for the web and stay safe on the
desktop), because a cross-document transition aborts the WebKitGTK web process
in software-rendered setups. Set `native.viewTransitions: "auto"` to keep them.

### Developer tools

The webview's inspector is on in `krate native dev` and off in a release build.
Set `native: { debug: true }` to keep it in a release build (to look at a bug on
a user's machine, for example). F12 or Ctrl+Shift+I opens it (Cmd+Option+I on
macOS); see [Developer tools](/docs/native/dev/#developer-tools).

## Footprint (Linux, measured)

Measured with `examples/native-tasks` (TypeScript and Go host code) on Linux x86-64
with WebKitGTK 2.54 and software rendering under Xvfb. Treat the numbers as an order
of magnitude; they move with the machine and the WebKitGTK build.

| What | Size |
|------|------|
| `krate-shell` | 12.3 MB; the smaller shells that a release takes when it can are 9.1 to 10.7 MB ([sizes](/docs/native/release/)) |
| The Go host of the example | 6.5 MB in a release |

Memory is measured with `krate native profile --memory` (it needs a display and
the system webview; see the [release page](/docs/native/release/#measuring-memory)).
Summing the resident size of every process counts the shared WebKit libraries once
per process, so it overstates the footprint. The table uses two numbers per process:
**PSS** (private pages plus an equal share of each shared page; PSS values add up to
the real total) and **private dirty** (written pages only this process holds, the
memory that cannot be dropped without swapping). The **floor** is a blank one-line
page in the same shell and window size with no host code: it is what the system
webview costs before your app does anything, so *app minus floor* is the part
Krate and your app can change.

20 s after the page loaded, medians of three runs, MB as PSS / private dirty:

| Process | App | Floor | App minus floor |
|---------|-----|-------|-----------------|
| Shell | 86 / 24 | 84 / 24 | +3 / +0 |
| Go host child | 7 / 2 | none | +7 / +2 |
| WebKit web process | 83 / 18 | 74 / 16 | +9 / +3 |
| WebKit network process | 29 / 12 | 29 / 12 | 0 / 0 |
| **Total** | **207 / 56** | **187 / 51** | **+20 / +5** |

Runs differ by a few MB, and the floor moves with the WebKitGTK build and with what
else uses WebKit on the machine, so compare the last column.
