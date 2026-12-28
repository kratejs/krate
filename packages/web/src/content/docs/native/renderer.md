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

The renderer is linked into a shell of its own, `krate-shell-native`. The
`@krate/core-<platform>` packages have it next to `krate`, where it is found
without a setting, from the first release that has this renderer. In a checkout
of Krate, build it and name it:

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
    rendererWindow: "cpu",    // default native window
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

### Windows x64 GPUI preview

On Windows x64, the default source build of the native shell includes GPUI.
With `renderer: "native"`, set `rendererWindow: "gpui"` or run
`krate native dev --renderer native --window gpui`. Krate still lays out and
rasterizes the page on the CPU. GPUI presents changed regions through Direct3D
11 on the same Win32 event loop. A speedup depends on the workload and GPU.

A shell without GPUI rejects an explicit request. Select `--window cpu` for
one run or restore `rendererWindow: "cpu"` in the config. Clear any
`KRATE_NATIVE_WINDOW` override first. On physical Windows hardware, check
monitor changes, IME, dialogs and Narrator separately from simulated zoom.
[Share GPUI results](https://github.com/kratejs/krate/issues/183).

### WebView support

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

## Compiled page scripts

The renderer can also run page scripts as a library of the app, compiled from
Rust that `krate native build` writes. It is off unless the config asks for it
and is not ready for apps: it has seen little use, and parts of the DOM are
missing.

```ts
native: {
  renderer: "native",
  scripts: {
    compile: "auto",            // "never" (default), "auto" or "always"
    maxSize: 256,               // KiB, see below
    overrides: { search: "engine" },
  },
}
```

With `auto`, a machine without a toolchain still builds the app: the build says
that the scripts were not compiled, why, and what to install, and the pages run
on the script engine. With `always` this is the error
[KR7310](/docs/reference/diagnostics/#kr7310).

`krate native dev` and `test` always use the engine.

### How the renderer uses it

The shell chooses for each document from `app/logic.json`. A page listed as
compiled runs the code of the library, any other page runs on the script engine,
and going from one to the other loads a new document. History, `localStorage`,
`sessionStorage` and cookies are the same for both.

A library that is missing, or that was built for another version of the
renderer, leaves its pages to the engine, with a line on stderr.
`KRATE_LOGIC=engine` does the same for every page, to tell a bug of the compiled
code from any other.

What a test or a tool evaluates in a compiled page (`query`, the test driver)
runs in an engine that is started for it and runs none of the page's scripts.

### What it needs

- [Rust](https://rustup.rs) 1.98 or newer, with `cargo` in `PATH` or in
  `~/.cargo/bin`.
- A linker: a C compiler on Linux, the Xcode command line tools on macOS, the
  Build Tools of Visual Studio on Windows.
- No network. The runtime that the generated code uses is part of `krate`, with
  the three crates it depends on, so it always fits the compiler.
- For another target, its standard library (`rustup target add`) and a linker
  for it, named by `CARGO_TARGET_<TRIPLE>_LINKER` or in your cargo config.
  Otherwise build on that system. A library linked on Linux needs a glibc at
  least as new as that of the machine that built it.

The work is in `.krate/native/logic` of the project, which can be removed. The
first build takes from half a minute to several minutes, later ones only what
changed.

### Which scripts are compiled

A compiled script is about nine times as large as its JavaScript. A script over
`maxSize` that at most one page in ten can reach stays on the engine, and so do
the pages that can reach it, since a page cannot mix the two. The build names
each large script, its size, the pages that use it and what became of it.
`overrides` decides for one script, named without the hash in its file name.
Pages whose scripts make code out of text (`eval`, `new Function`, `with`), or
use something that is not compiled yet, run on the engine too.

The app has the library in `app/logic` and the list of its pages in
`app/logic.json`. A release for one target carries both in its executable;
`krate native package` puts the library beside the program, where the signature
of the system covers it. Updates replace it together with the shell.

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
  Automation on Windows and the accessibility API of macOS. The note, table,
  error and modal fixtures check names, roles, state and focus against
  Chromium and inspect each native adapter. Screen reader checks remain open.
- Input methods in `input` and `textarea`: the text is underlined while it is
  composed, and the page hears the events in the order of Chromium. Dead keys and
  compose sequences. On Linux the method of the X server (XIM), which IBus and
  fcitx offer.
- Files dropped onto a view from another program, with their paths.
- Global shortcuts, the theme and the screens.
- On a visibility change reported by the window, the document updates
  `hidden` and `visibilityState` and sends `visibilitychange`. Minimizing
  and restoring are separate transitions. Moving keyboard focus alone does
  not hide the page. Rebuild compiled pages to include this behavior and
  the correction to the Shift and Alt flags in input events.
- On Windows a pen and fingers: `pointerType` and pressure, scrolling by finger
  with a fling and `touch-action`, the events of a tap in the order of Chromium,
  the context menu, text selection and drag and drop for a finger that rests,
  and drag regions of the page. Not tried on a touch screen yet.
- The text around the caret for input methods: reconversion on Windows and macOS,
  and the list of accents of a held key on macOS. Not tried on either system.
- Tooltips of the `title` attribute: the system's on macOS, drawn by the renderer
  elsewhere.
- `prefers-color-scheme`, `prefers-reduced-motion` and `prefers-contrast` as the
  system has them, in style sheets and `matchMedia`. On Linux reduced motion is
  GTK's `gtk-enable-animations=false`. A change is taken up when a window of the
  app comes to the front.
- A picture of what is dragged out of a window goes with the pointer.
- On macOS undo and redo of the Edit menu, and secure keyboard entry while a
  password field has the keyboard. On Windows the caret of the system follows
  the text field, for magnifiers.
- [Transparent windows, backdrops and vibrancy](/docs/native/window-chrome/),
  on macOS and Windows: what the page paints no background over shows what is
  behind it. Not tried on either system yet.
- On Windows also the badge and progress in the taskbar, thumbnail buttons, the
  jump list, and a title bar overlay with the snap layouts of Windows 11.
  Installers of such an app do not install the WebView2 runtime.
- What does not go through a window works as with the webview: files, databases,
  workers, the updater, notifications, the tray and the like.
- `krate native dev` with hot reload, style sheets swapped in place and a plain
  error overlay; `krate native test` and the [driver](/docs/native/testing/).

## Text and transformed controls

The renderer lays out lines in CSS pixels. At higher display densities it
rounds font metrics on that grid before mapping the line to the display.
System font selection and smoothing can still change how text looks. Check
links near line breaks and test text selection in the writing modes you use.

Perspective transforms apply to a flat group. Back faces hidden with
`backface-visibility: hidden` receive no clicks. Very large groups can use
a lower-resolution image, and the window has a limit on nested projections
and total raster size. Keep essential controls clear of the camera plane.
The clickable part of a control crossing it can differ from Chromium.

## Scrollbars

Scrollbars are those of the system. On Windows they are always there and take
room beside the content, as in WebView2. On Linux they show over the content
while it scrolls, as in WebKitGTK, unless GTK is told otherwise
(`GTK_OVERLAY_SCROLLING=0` or `gtk-overlay-scrolling=false`). macOS follows the
"Show scroll bars" setting. `scrollbar-width`, `scrollbar-color`,
`scrollbar-gutter` and `::-webkit-scrollbar` work; `KRATE_SCROLLBARS=classic`
or `overlay` picks one kind to look at a page with.

## What is unsupported

Calls into these areas answer `unsupported`, or have no effect; guard them with
`supports()`.

**A web engine by definition**, so these will not come:
[remote content](/docs/native/remote/) and browser extensions, printing and PDF, the automation endpoint and the
web inspector, camera, microphone, screen capture and location.

**Not built yet:**

- The spelling checker: no underlines, no suggestions in the context menu.
- On macOS the bounce at the end of a page, and Control-T.
- Transparent windows on Linux, and the icon of the old kind of tray.
- The dock, the panel, the command menu and the inspector of the dev overlay.
- Wayland: windows go through XWayland.

**Downloads** work for links with `download`, to a file of the app or to a
`blob:` or `data:` URL, with `@krate/app/downloads` as with a web view.
**Cookies** of `@krate/app/cookies` are kept for `http` and `https` addresses,
and nothing sends them: pages reach their app only.

## What the build tells

For an app with `native.renderer: "native"` (or `--renderer native`),
`krate native build`, `dev`, `test` and `check` read the source of the project
and name what cannot work, with the file and line.

[KR7320](/docs/reference/diagnostics/#kr7320), **needs a web engine**. An error:

| Use | Instead |
| --- | --- |
| `<iframe>` with another site | a link that opens in the browser of the system |
| `new RTCPeerConnection()` | check for it and offer something else |
| `getUserMedia`, `getDisplayMedia` | files the user picks |
| `navigator.geolocation` | ask the user for the place |
| `requestMediaKeySystemAccess` (DRM) | a player in the browser of the system |
| a PDF in `<iframe>`, `<embed>` or `<object>` | open the file with the program of the system |
| a browser plugin (`type="application/x-..."`) | HTML |
| `window.print()` | export a file |
| `@krate/app` remote, extension, automation, `print`, `printToPdf` | guard with `supports()` |

`native.extensions` in the config is an error too. Calls of `@krate/app/media`
answer but nothing ever happens, so they are warnings, as are Go host files that
import these areas.

[KR7321](/docs/reference/diagnostics/#kr7321), **not written yet**. A warning;
nothing here needs a web engine:

- `getContext()` of a canvas, which returns `null`: 2D, WebGL and WebGPU alike;
  `navigator.gpu`; imports of `three`, `konva`, `pixi.js`, `chart.js`,
  `@babylonjs/core`, `@react-three/fiber` and the Krate packages for them.
- Video and audio playback, Web Audio.
- Frames of pages of the app, and other `<embed>` and `<object>`.
- In page scripts: `WebSocket`, `EventSource`, workers, service workers,
  IndexedDB, WebAssembly, `Intl`, `crypto.subtle`,
  `Notification`, `requestFullscreen`, and `fetch` of another site.
- `native.automation`.
- In a build for Linux: `native.window.transparent`, `backdrop` and `vibrancy`.
  A build for macOS or Windows draws them and does not report them.

A use that the code checks for first is not reported: `"serviceWorker" in
navigator`, `typeof RTCPeerConnection`, `supports()`, `?.` or an early return.
Where the check is elsewhere, such as in a constant tested later or a `try`
around the call, an error becomes a warning. A `catch` that a helper function
adds is not seen. For such a use, `native: { lean: { ignore: ["KR7320"] } }`
turns the errors into warnings; a listed `KR7321` is not reported.

What is read is the source below `src`, the pages and `public`. Code of packages
and HTML files are not read, and a call written so that the names do not stand in
it (`navigator["geo" + "location"]`) is not found.

## Packages

On Linux, `krate-shell-native` is linked with the C library and `libgcc` only.
While it runs it opens `libfontconfig.so.1`, `libX11.so.6`, `libX11-xcb.so.1`,
`libXcursor.so.1`, `libXi.so.6` and `libxkbcommon-x11.so.0`. The packages of an
app with this renderer depend on these, and not on WebKitGTK:

- `.deb`: `libc6`, `libgcc-s1`, `libfontconfig1`, `libx11-6`, `libx11-xcb1`,
  `libxcursor1`, `libxi6`, `libxkbcommon-x11-0`; recommends
  `xdg-desktop-portal`, `zenity` or `kdialog` for file dialogs.
- `.rpm`: the sonames, such as `libX11.so.6()(64bit)`.
- snap: the same libraries as `stage-packages`.
- Flatpak: the GNOME runtime has them. The app asks for `--socket=x11`, because
  it has no Wayland window, and not for `--device=dri`.
- AppImage and `.tar.gz`: nothing is bundled, so the machine needs the libraries,
  which desktop installations have.

`krate native doctor` asks the shell to load each of them and names what is
missing. On macOS and Windows the packages are those of the webview, with this
shell inside; Windows installers leave the WebView2 runtime out.

## File dialogs on Linux

The dialogs that choose files are those of the desktop portal
(`xdg-desktop-portal` with a backend for the desktop). Without it, or when it
fails, `zenity` or `kdialog` is asked, whichever is installed (`kdialog` first on
KDE). With none of them the call answers `unsupported` and the shell logs why.
A dialog that is asked for while the system is still finding out that it has no
portal (some seconds after the start) comes back as canceled, with the reason in
the log.

## Inspecting pages in development

```sh
krate native dev --renderer native --inspector
```

Console messages and errors of the pages are printed in this terminal. An error
names the file and line of the script as it was built: no source maps are
written, so it is not the line of the `.tsx`. With `--inspector`, lines typed in
the terminal are commands:

```text
tree [selector]     the elements with their boxes
inspect <selector>  the box, attributes and computed styles of the first match
eval <expression>   the value of an expression in the page
views               the open views
view <id>           ask that view from now on
help
```

The commands run scripts in the page through the control channel of `--dev`, so
they work with the webview too. Nothing of the inspector is in a built app.

## Checking the appearance of a page

The native renderer lays out and paints CSS itself. It supports short balanced
headings, basic `text-wrap: pretty` wrapping, tab stops, quotes and counters,
`accent-color` on common controls, gradient backgrounds, background blending
and luminance masks. A gradient can also paint a border with stretched
slices. Use `text-decoration-skip-ink: none` for an uninterrupted underline
through letters such as g and y. To outline a heading, use
`-webkit-text-stroke: 1px currentColor`. With a contrasting stroke colour,
`paint-order: stroke fill` keeps the fill visible over the inside edge of
the outline.

`content-visibility: hidden` can hide the contents of a
block, flex or grid box while keeping the box and its background.

On macOS the native renderer uses Core Text for ordinary grayscale text.
Use `-webkit-font-smoothing: antialiased` to turn off extra smoothing on
that text. The property inherits, so it can be set on a parent. Synthetic
bold or slanted text may use the fallback rasterizer.

Use `writing-mode: vertical-rl` or `vertical-lr` to run text in vertical
columns. With `text-orientation: upright`, Latin letters stay upright.
Check mixed scripts, line breaks and editing in the target app.

Perspective applies to a flattened group. The renderer projects that
group as a single surface, so fine detail can soften. It does not sort
overlapping children by depth across groups. Very large or deeply nested
projections can exceed the surface budget and disappear.

For consistent layout, ship the same fonts and weights with your app and
check both light and dark mode at the widths your readers use. Text edges,
line breaks near the end of a line, form controls, rounded dotted borders
and shadows can differ from Chromium. Check pages using subgrid or columns
separately. The resize grip on a textarea is visual only.

## Known defects

- Screen readers on Linux read a line with a link in it in pieces, and have no
  commands for the cells of a table. AccessKit, which brings the tree to the
  system, has neither yet.
- A box with `position: fixed` and no `z-index` paints over a later sticky or
  relative box where the two overlap, instead of under it.
- No WebAssembly, no `Intl` and no `EventSource` in page scripts.
- Shadow DOM and custom elements run on the script engine: pages whose scripts
  use `attachShadow` or `customElements` are not compiled. `adoptedStyleSheets`,
  `exportparts`, manual slot assignment and form-associated elements are missing.
  An element with an `id` is no global variable. `fetch` reaches nothing but the
  app itself.
- A `<select>` with `multiple` or a `size` above one cannot be used as a list box.
  `datalist` and the pickers of color, date and time inputs are missing.
- Text selection works within one block at a time.
- On Windows fingers scroll without a bounce, and text is smoothed in shades of
  gray, not with ClearType.
- On Windows the cursors for grabbing, zooming, cells and the like are stand-ins,
  and `cursor: none` shows the arrow.
- Style sheets are read as UTF-8, as UTF-16 with a byte order mark, or as
  windows-1252. `@charset` is ignored.
- Pages see `https://app.localhost` as their origin, as they do on Windows, and
  not `krate://app`.
- Style sheets, scripts, fonts and images are loaded while the page waits for them.
- On Linux a window can be made smaller than its split views allow.
