---
title: Native renderer
order: 16
description: An experimental renderer that draws pages without a webview, on Linux, macOS and Windows. How to turn it on, what works, what does not, known defects.
---

# Native renderer

> **Experimental.** Part of [Krate Native](/docs/native/). Linux (X11), and
> macOS 12 and later and Windows as previews that have seen little use; in no
> release yet, and off unless you turn it on. Pages that work in the webview can look or behave
> differently here; the list of known defects below is not complete.

By default a Krate Native window is the system webview: WebKitGTK, WKWebView or
WebView2. The native renderer is a second way to show the same app without any
webview. The HTML and CSS Krate emits are styled and laid out by a document
engine written in Rust, page scripts run on QuickJS with a DOM over that
document, and the result is drawn into a window the shell opens itself.

What you give up is the web engine: everything a browser does beyond showing your
pages is either reimplemented or missing.

## Turning it on

The renderer is linked into a shell of its own, `krate-shell-native`. Build it in
a checkout of Krate:

```sh
cargo build --release -p krate-native-shell
export KRATE_SHELL=$PWD/target/release/krate-shell-native
```

Then ask for it in the config:

```ts
// krate.config.ts
export default defineConfig({
  native: {
    renderer: "native",       // "webview" is the default
    rendererWindow: "cpu",    // the only one so far, and the default
  },
});
```

Or for one run, without touching the config:

```sh
krate native dev --renderer native
krate native build --renderer native --window cpu
krate native test --renderer native
```

`native.renderer` and `native.rendererWindow` are written to
[app.json](/docs/native/app-json/) as `renderer` and `rendererWindow`. The
config key is `rendererWindow` because `native.window` is the main window's
block; the command-line flag is `--window`. An app that asks for a renderer its
shell does not have ends with an error; it never opens in the webview instead.

`KRATE_NATIVE_RENDERER` and `KRATE_NATIVE_WINDOW` override both for an app that is
already built.

The same shell also runs apps in the webview. Built with
`--no-default-features --features script,sqlite,typescript` it has the native
renderer only and is a little smaller; an app that asks for the webview then ends
with an error.

## How a page loads

`krate native build` compiles the larger scripts of an app that names the native
renderer to bytecode, in `app/scripts`, so that a page does not wait for a compiler.
A script that was changed since is compiled when the page loads. An app that asks
for the renderer only when it is run (`KRATE_NATIVE_RENDERER`) has no such
directory and works the same, a little slower.

A page is drawn before its deferred and module scripts run, as in a browser:
what the build rendered shows first, and then the page hydrates.

## What works

- Pages: the document, style sheets, scripts, fonts and images, all served by
  the shell exactly as for a webview. Client navigation, history,
  `localStorage`, which all views of an app share.
- Host calls to Go and TypeScript host code, host signals, streams, errors as
  `KrateError`.
- Several windows and [split views](/docs/native/views/), each page with its own
  script engine, history and permission scope.
- The [window](/docs/native/sdk-ui/) area, and
  [window chrome](/docs/native/window-chrome/) of a window without a title bar:
  drag regions and edges that resize.
- Page zoom, find in page, and capture of a view or of the whole page to a PNG.
- On macOS the menu bar, menus, context menus, the lists of selects, messages and
  file dialogs are those of the system, with its key bindings and input methods.
- On Linux and Windows, [menus](/docs/native/sdk-ui/): the app menu as a menu bar inside the window,
  menus at a point, the context menu with its policies and commands. The renderer
  draws them itself, so they follow the desktop only in light and dark.
- Message dialogs, also behind `alert`, `confirm` and `prompt`. On Windows those
  of the app are the system's. File dialogs are the system's: on Linux the desktop
  portal's (`xdg-desktop-portal`), and `unsupported` without one.
- The clipboard with every format: text, HTML, images, files and formats of your
  own.
- Screen readers: roles, names, states, live regions and text of the pages, the menu
  bar, and the menus and dialogs the renderer draws, over AT-SPI on Linux, UI
  Automation on Windows and the accessibility API of macOS. Checked with a client of
  AT-SPI and against the tree of Chromium; no screen reader has been tried, and the
  Windows and macOS sides have not run yet.
- Input methods in `input` and `textarea`: the text is underlined while it is
  composed, and the page hears the events in the order of Chromium. Dead keys and
  compose sequences. On Linux the method of the X server (XIM), which IBus and
  fcitx offer.
- Files dropped onto a view from another program, with their paths.
- Global shortcuts, the theme and the screens.
- On Windows also the badge and progress in the taskbar, thumbnail buttons, the
  jump list, and a title bar overlay with the snap layouts of Windows 11.
  Installers of such an app do not install the WebView2 runtime.
- What does not go through a window works as with the webview: files, databases,
  workers, the updater, notifications, the tray and the like.
- `krate native dev` with hot reload, style sheets swapped in place and a plain
  error overlay; `krate native test` and the [driver](/docs/native/testing/).

## What is unsupported

Calls into these areas answer `unsupported`; guard them with `supports()`.

**A web engine by definition**, so these will not come:
[remote content](/docs/native/remote/) and browser extensions, cookies and site
data, downloads of the engine, printing and PDF, the automation endpoint and the
web inspector, camera, microphone, screen capture and location.

**Not built yet:**

- Undo and redo in text fields, and the spelling items of the context menu. On
  macOS also vibrancy, the list of accents of a held key, and the bounce at the
  end of a page.
- Transparent windows, backdrops of Windows, and the icon of the old kind of tray.
- The dock, the panel, the command menu and the inspector of the dev overlay,
  which need a shadow DOM.
- Wayland: windows go through XWayland.
- Typing in an element with `contenteditable`.
- On Linux the packages of `krate native package` name the libraries of the webview as
  what they depend on.
- Checks of the build: an app that uses an unsupported area learns it when the call
  answers.

## Known defects

- Screen readers on Linux read a line with a link in it in pieces, and have no
  commands for the cells of a table. AccessKit, which brings the tree to the
  system, has neither yet.
- The page gets no HTML drop event, and there is no drag and drop inside a page.
- A box with `position: fixed` and no `z-index` paints over a later sticky or
  relative box where the two overlap, instead of under it.
- No WebAssembly, no `Intl`, no shadow DOM and no `EventSource` in page scripts.
  An element with an `id` is no global variable. `fetch` reaches nothing but the
  app itself.
- A `<select>` with `multiple` or a `size` above one cannot be used as a list box.
  `datalist` and the pickers of color, date and time inputs are missing.
- Text selection works within one block at a time.
- On Windows a pen and fingers act as the mouse, fingers scroll without a bounce,
  and text is smoothed in shades of gray, not with ClearType.
- Style sheets are read as UTF-8, as UTF-16 with a byte order mark, or as
  windows-1252. `@charset` is ignored.
- Pages see `https://app.localhost` as their origin, as they do on Windows, and
  not `krate://app`.
- Style sheets, scripts, fonts and images are loaded while the page waits for them.
- On Linux a window can be made smaller than its split views allow.
